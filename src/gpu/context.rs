//! GPU context management
//!
//! GBM + EGL + OpenGL ES setup

use crate::drm::DrmFramebuffer;
use crate::font::freetype::LcdMode;
use anyhow::{anyhow, Context, Result};
use gbm::AsRaw;
use glow::HasContext;
use khronos_egl as egl;
use log::info;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

// EGL_PLATFORM_GBM_KHR (EGL extension)
const EGL_PLATFORM_GBM_KHR: egl::Enum = 0x31D7;

/// GBM device
pub struct GbmDevice {
    // Drop the EGL display before its GBM device on early return.
    prepared: Option<(Prepared, Option<super::Renderers>)>,
    device: gbm::Device<std::fs::File>,
}

impl GbmDevice {
    /// Create GBM device from DRM file descriptor
    pub fn new(drm_file: std::fs::File) -> Result<Self> {
        let device = gbm::Device::new(drm_file)
            .map_err(|e| anyhow!("Failed to create GBM device: {:?}", e))?;
        info!("GBM device created");
        Ok(Self { device, prepared: None })
    }

    pub fn prepare(file: std::fs::File, input_pending: &AtomicBool, mode: LcdMode) -> Result<Self> {
        let mut device = Self::new(file)?;
        crate::latency::startup_mark("gbm");
        let prepare = || -> Result<_> {
            let context = EglContext::prepare(device.device())?;
            // A scheduling hint only. The scoped join synchronizes ownership.
            // Avoid the extra context switch if input is already available.
            let renderers = if input_pending.load(Ordering::Relaxed) {
                context.prepare_renderers(input_pending, mode)?
            } else {
                None
            };
            Ok((context, renderers))
        };
        match prepare() {
            Ok(prepared) => device.prepared = Some(prepared),
            Err(error) => log::warn!("Retrying EGL setup on the display thread: {error:#}"),
        }
        Ok(device)
    }

    pub fn window(&mut self, surface: &GbmSurface) -> Result<(EglContext, Option<super::Renderers>)> {
        if let Some((prepared, renderers)) = self.prepared.take() {
            match prepared.bind(surface.surface()) {
                Ok(context) => return Ok((context, renderers)),
                Err(error) => log::warn!("Retrying EGL window on the display thread: {error:#}"),
            }
        }
        Ok((EglContext::new(self.device(), surface.surface())?, None))
    }

    /// Reference to internal device
    pub fn device(&self) -> &gbm::Device<std::fs::File> {
        &self.device
    }
}

/// GBM surface
#[allow(dead_code)]
pub struct GbmSurface {
    surface: gbm::Surface<DrmFramebuffer>,
    width: u32,
    height: u32,
}

impl GbmSurface {
    /// Create GBM surface
    pub fn new(device: &gbm::Device<std::fs::File>, width: u32, height: u32) -> Result<Self> {
        let surface = device
            .create_surface::<DrmFramebuffer>(
                width,
                height,
                gbm::Format::Argb8888,
                gbm::BufferObjectFlags::SCANOUT | gbm::BufferObjectFlags::RENDERING,
            )
            .map_err(|e| anyhow!("Failed to create GBM surface: {:?}", e))?;

        info!("GBM surface created: {}x{}", width, height);
        Ok(Self {
            surface,
            width,
            height,
        })
    }

    /// Reference to internal surface
    pub fn surface(&self) -> &gbm::Surface<DrmFramebuffer> {
        &self.surface
    }

    /// Lock front buffer and get buffer object
    pub fn lock_front_buffer(&self) -> Result<gbm::BufferObject<DrmFramebuffer>> {
        unsafe {
            self.surface
                .lock_front_buffer()
                .map_err(|e| anyhow!("Failed to lock front buffer: {:?}", e))
        }
    }

    #[allow(dead_code)]
    pub fn width(&self) -> u32 {
        self.width
    }

    #[allow(dead_code)]
    pub fn height(&self) -> u32 {
        self.height
    }
}

/// EGL instance type (dynamic loading)
type EglInstance = egl::Instance<egl::Dynamic<libloading::Library, egl::EGL1_5>>;

/// EGL context
pub struct EglContext {
    instance: EglInstance,
    display: egl::Display,
    context: Option<egl::Context>,
    lost: std::cell::Cell<bool>,
    surface: egl::Surface,
    buffer_age: bool,
    // On a failed rebind the candidate can still be current. Retain its
    // native window until Drop unbinds and terminates EGL.
    stranded_window: Option<GbmSurface>,
    #[allow(dead_code)]
    config: egl::Config,
}

// Always detached before transfer to the display thread.
struct Prepared {
    instance: Option<EglInstance>,
    display: egl::Display,
    context: egl::Context,
    config: egl::Config,
}

// SAFETY: EGL handles can move between threads when the context is not
// current. The worker owns the display exclusively until join. bind consumes
// this wrapper, so the current context and its window remain thread-local.
unsafe impl Send for Prepared {}

impl Drop for Prepared {
    fn drop(&mut self) {
        if let Some(instance) = &self.instance {
            let _ = instance.destroy_context(self.display, self.context);
            let _ = instance.terminate(self.display);
        }
    }
}

impl EglContext {
    /// Initialize EGL with GBM platform
    pub fn new(
        gbm_device: &gbm::Device<std::fs::File>,
        gbm_surface: &gbm::Surface<DrmFramebuffer>,
    ) -> Result<Self> {
        Self::prepare(gbm_device)?.bind(gbm_surface)
    }

    fn prepare(gbm_device: &gbm::Device<std::fs::File>) -> Result<Prepared> {
        crate::latency::startup_mark("egl_load_start");
        // Load EGL library
        let lib = unsafe {
            libloading::Library::new("libEGL.so.1")
                .or_else(|_| libloading::Library::new("libEGL.so"))
                .context("Failed to load EGL library")?
        };

        crate::latency::startup_mark("egl_dlopen");
        let instance: EglInstance = unsafe {
            egl::DynamicInstance::<egl::EGL1_5>::load_required_from(lib)
                .context("Failed to create EGL instance")?
        };

        crate::latency::startup_mark("egl_symbols");
        // Get display with GBM platform
        let display = unsafe {
            instance
                .get_platform_display(
                    EGL_PLATFORM_GBM_KHR,
                    gbm_device.as_raw() as *mut c_void,
                    &[egl::ATTRIB_NONE],
                )
                .context("Failed to get EGL display")?
        };

        crate::latency::startup_mark("egl_platform_display");
        // Initialize EGL
        instance
            .initialize(display)
            .context("Failed to initialize EGL")?;

        crate::latency::startup_mark("egl_initialize");
        // Prepared only takes ownership after context creation succeeds.
        let cleanup_display = super::Cleanup::new(|| { let _ = instance.terminate(display); });

        // Get version info
        if let Ok(version_str) = instance.query_string(Some(display), egl::VERSION) {
            info!("EGL version: {}", version_str.to_string_lossy());
        }

        // Bind OpenGL ES API
        instance
            .bind_api(egl::OPENGL_ES_API)
            .context("Failed to bind OpenGL ES API")?;

        crate::latency::startup_mark("egl_config_start");
        // Choose config (try ES3, fallback to ES2)
        let config = Self::choose_config(&instance, display, egl::OPENGL_ES3_BIT)
            .or_else(|_| Self::choose_config(&instance, display, egl::OPENGL_ES2_BIT))
            .context("Failed to choose EGL config")?;

        crate::latency::startup_mark("egl_choose_config");
        let context = Self::create_context(&instance, display, config)?;
        crate::latency::startup_mark("egl_create_context");
        cleanup_display.disarm();
        Ok(Prepared { instance: Some(instance), display, context, config })
    }
}

impl Prepared {
    fn prepare_renderers(&self, input_pending: &AtomicBool, mode: LcdMode) -> Result<Option<super::Renderers>> {
        let instance = self.instance.as_ref().unwrap();
        if !instance.query_string(Some(self.display), egl::EXTENSIONS)
            .is_ok_and(|s| s.to_bytes().split(|&b| b == b' ').any(|ext| ext == b"EGL_KHR_surfaceless_context"))
        {
            return Ok(None);
        }
        crate::latency::startup_mark("surfaceless_start");
        instance.make_current(self.display, None, None, Some(self.context))
            .context("Failed to bind surfaceless EGL context")?;
        // SAFETY: this worker exclusively owns the current context. No window
        // framebuffer is used. Only GL object names leave the worker.
        let gl = unsafe { glow::Context::from_loader_function(|name| {
            instance.get_proc_address(name).map(|p| p as *const c_void).unwrap_or(std::ptr::null())
        }) };
        crate::latency::startup_mark("worker_gles_symbols");
        let mut result = super::Renderers::new(&gl, mode);
        if let Ok(renderers) = &mut result {
            // llvmpipe compiles its raster pipeline on the first draw. Hide
            // that work only when seat enumeration still blocks presentation.
            if input_pending.load(Ordering::Relaxed)
                && unsafe { gl.get_parameter_string(glow::RENDERER) }.starts_with("llvmpipe")
            {
                renderers.text.prime(&gl, mode);
            }
        }
        drop(gl);
        // Never transfer a current context. On failure the caller drops both
        // the display and its objects here and retries on the main thread.
        if let Err(error) = instance.make_current(self.display, None, None, None) {
            let _ = instance.release_thread();
            return Err(error).context("Failed to release surfaceless EGL context");
        }
        let _ = instance.release_thread();
        result.map(Some)
    }

    fn bind(mut self, gbm_surface: &gbm::Surface<DrmFramebuffer>) -> Result<EglContext> {
        let instance = self.instance.as_ref().unwrap();
        let (display, config, context) = (self.display, self.config, self.context);
        // EGL's client API selection is per thread.
        instance.bind_api(egl::OPENGL_ES_API).context("Failed to bind OpenGL ES API")?;
        crate::latency::startup_mark("window_start");
        // Create window surface (wrap GBM surface)
        // Try create_platform_window_surface, fallback to create_window_surface
        let surface = EglContext::window(instance, display, config, gbm_surface)?;

        crate::latency::startup_mark("egl_window_surface");
        let cleanup_surface = super::Cleanup::new(|| { let _ = instance.destroy_surface(display, surface); });

        // Make context current
        instance
            .make_current(display, Some(surface), Some(surface), Some(context))
            .context("Failed to make EGL context current")?;

        crate::latency::startup_mark("egl_make_current");
        cleanup_surface.disarm();
        let buffer_age = instance.query_string(Some(display), egl::EXTENSIONS)
            .is_ok_and(|s| s.to_bytes().split(|&b| b == b' ').any(|ext| ext == b"EGL_EXT_buffer_age"));
        info!("EGL context created, buffer age={buffer_age}");

        Ok(EglContext {
            instance: self.instance.take().unwrap(),
            display,
            context: Some(context),
            lost: std::cell::Cell::new(false),
            surface,
            buffer_age,
            stranded_window: None,
            config,
        })
    }
}

impl EglContext {
    pub fn buffer_age(&self) -> usize {
        const EGL_BUFFER_AGE_EXT: egl::Int = 0x313D;
        if !self.buffer_age { return 0; }
        self.instance.query_surface(self.display, self.surface, EGL_BUFFER_AGE_EXT)
            .unwrap_or(0).max(0) as usize
    }

    fn window(
        instance: &EglInstance,
        display: egl::Display,
        config: egl::Config,
        gbm_surface: &gbm::Surface<DrmFramebuffer>,
    ) -> Result<egl::Surface> {
        let surface = unsafe {
            instance
                .create_platform_window_surface(
                    display,
                    config,
                    gbm_surface.as_raw() as *mut c_void,
                    &[egl::ATTRIB_NONE],
                )
                .or_else(|_| {
                    instance.create_window_surface(
                        display,
                        config,
                        gbm_surface.as_raw() as egl::NativeWindowType,
                        None,
                    )
                })
                .context("Failed to create EGL surface")?
        };

        Ok(surface)
    }

    /// Keep the old surface alive until KMS accepts the new framebuffer.
    pub fn try_window(
        &mut self,
        gbm: GbmSurface,
        submit: impl FnOnce(&Self, &GbmSurface) -> Result<()>,
    ) -> Result<GbmSurface> {
        anyhow::ensure!(!self.context_lost(), "EGL recovery pending");
        let candidate = Self::window(&self.instance, self.display, self.config, gbm.surface())?;
        let bind = |surface| {
            self.instance.make_current(
                self.display,
                Some(surface),
                Some(surface),
                self.context,
            )
        };
        if let Err(e) = bind(candidate) {
            self.record_error(&e);
            let _ = self.instance.destroy_surface(self.display, candidate);
            return Err(e.into());
        }
        let old = std::mem::replace(&mut self.surface, candidate);
        if let Err(err) = submit(self, &gbm) {
            // A lost context cannot restore the old binding. Unbind before
            // dropping the candidate's native GBM window and rebuild on old.
            let restored = if self.context_lost() { Err(egl::Error::ContextLost) } else { bind(old) };
            if let Err(e) = restored {
                self.record_error(&e);
                if !self.context_lost() || self.instance.make_current(self.display, None, None, None).is_err() {
                    self.stranded_window = Some(gbm);
                    let _ = self.instance.destroy_surface(self.display, old);
                    return Err(e).context("Cannot restore EGL surface");
                }
            }
            self.surface = old;
            let _ = self.instance.destroy_surface(self.display, candidate);
            return Err(err);
        }
        let _ = self.instance.destroy_surface(self.display, old);
        Ok(gbm)
    }

    pub fn check_window(&self) -> Result<()> {
        anyhow::ensure!(self.stranded_window.is_none(), "Cannot safely resume EGL after window restore failure");
        Ok(())
    }

    fn create_context(instance: &EglInstance, display: egl::Display, config: egl::Config) -> Result<egl::Context> {
        // Create context (try ES3, fallback to ES2)
        let context_attribs_es3 = [egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE];
        let context_attribs_es2 = [egl::CONTEXT_CLIENT_VERSION, 2, egl::NONE];
        instance
            .create_context(display, config, None, &context_attribs_es3)
            .or_else(|_| instance.create_context(display, config, None, &context_attribs_es2))
            .context("Failed to create EGL context")
    }

    fn record_error(&self, error: &egl::Error) {
        if matches!(error, egl::Error::ContextLost) {
            self.lost.set(true);
        }
    }

    pub fn context_lost(&self) -> bool {
        self.lost.get()
    }

    /// Keep the native window and outstanding scanout buffers alive. GL
    /// object names from the old context must never be deleted in the new one.
    pub fn rebuild<T>(&mut self, init: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        self.check_window()?;
        if let Some(old) = self.context {
            self.instance.make_current(self.display, None, None, None)?;
            self.instance.destroy_context(self.display, old)?;
            self.context = None;
        }
        self.context = Some(Self::create_context(&self.instance, self.display, self.config)?);
        self.instance.make_current(self.display, Some(self.surface), Some(self.surface), self.context)?;
        let initialized = init(self)?;
        self.lost.set(false);
        Ok(initialized)
    }

    /// Swap buffers
    pub fn swap_buffers(&self) -> Result<()> {
        self.instance
            .swap_buffers(self.display, self.surface)
            .inspect_err(|e| self.record_error(e))
            .context("Failed to swap buffers")?;
        Ok(())
    }

    /// Choose EGL config
    fn choose_config(
        instance: &EglInstance,
        display: egl::Display,
        renderable_type: egl::Int,
    ) -> Result<egl::Config> {
        let config_attribs = [
            egl::SURFACE_TYPE,
            egl::WINDOW_BIT,
            egl::RED_SIZE,
            8,
            egl::GREEN_SIZE,
            8,
            egl::BLUE_SIZE,
            8,
            egl::ALPHA_SIZE,
            8,
            egl::DEPTH_SIZE,
            0,
            egl::RENDERABLE_TYPE,
            renderable_type,
            egl::NONE,
        ];

        let count = instance.matching_config_count(display, &config_attribs)?;
        let mut configs = Vec::with_capacity(count);
        instance.choose_config(display, &config_attribs, &mut configs)?;
        configs.into_iter().find(|config|
            instance.get_config_attrib(display, *config, egl::NATIVE_VISUAL_ID).ok()
                == Some(gbm::Format::Argb8888 as egl::Int)
        ).ok_or_else(|| anyhow!("No EGL window config for GBM ARGB8888"))
    }

    /// Let the driver free its shader compiler. Mesa keeps about 9 MB of
    /// built-in declarations and rebuilds them if another shader follows.
    pub fn release_shader_compiler(&self) {
        let release = self.get_proc_address("glReleaseShaderCompiler");
        if release.is_null() { return; }
        // SAFETY: OpenGL ES 2.0 and later define this symbol without
        // parameters or a result, and the context is current here.
        unsafe { std::mem::transmute::<*const c_void, extern "system" fn()>(release)() }
    }

    /// Load GL function pointers
    pub fn get_proc_address(&self, name: &str) -> *const c_void {
        self.instance
            .get_proc_address(name)
            .map(|f| f as *const c_void)
            .unwrap_or(std::ptr::null())
    }
}

impl Drop for EglContext {
    fn drop(&mut self) {
        let _ = self.instance.make_current(self.display, None, None, None);
        let _ = self.instance.destroy_surface(self.display, self.surface);
        if let Some(context) = self.context {
            let _ = self.instance.destroy_context(self.display, context);
        }
        let _ = self.instance.terminate(self.display);
    }
}

/// OpenGL ES version
#[derive(Clone, Copy, Debug)]
pub struct GlEsVersion {
    pub major: u32,
    pub minor: u32,
}

impl GlEsVersion {
    /// Parse version from GL_VERSION string (e.g., "OpenGL ES 3.1 Mesa 23.0.0")
    fn parse(version_str: &str) -> Self {
        // Look for "ES X.Y" pattern
        let default = Self { major: 3, minor: 0 };

        let es_pos = version_str.find("ES ");
        if let Some(pos) = es_pos {
            let after_es = &version_str[pos + 3..];
            let version_part: String = after_es
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();

            let parts: Vec<&str> = version_part.split('.').collect();
            if parts.len() >= 2 {
                if let (Ok(major), Ok(minor)) = (parts[0].parse(), parts[1].parse()) {
                    return Self { major, minor };
                }
            }
        }

        default
    }

    /// Check if ES 3.1+ (supports buffer_storage)
    pub fn supports_buffer_storage(&self) -> bool {
        self.major > 3 || (self.major == 3 && self.minor >= 1)
    }
}

/// OpenGL ES renderer
pub struct GlRenderer {
    gl: glow::Context,
    #[allow(dead_code)]
    es_version: GlEsVersion,
}

impl GlRenderer {
    /// Initialize OpenGL ES from EGL context
    pub fn new(egl: &EglContext) -> Result<Self> {
        let gl = unsafe { glow::Context::from_loader_function(|name| egl.get_proc_address(name)) };

        // Display OpenGL ES info and parse version
        let es_version = unsafe {
            let version = gl.get_parameter_string(glow::VERSION);
            let renderer = gl.get_parameter_string(glow::RENDERER);
            let vendor = gl.get_parameter_string(glow::VENDOR);
            info!("OpenGL ES: {}", version);
            info!("Renderer: {}", renderer);
            info!("Vendor: {}", vendor);

            let es_ver = GlEsVersion::parse(&version);
            info!(
                "Detected ES {}.{} (buffer_storage: {})",
                es_ver.major,
                es_ver.minor,
                es_ver.supports_buffer_storage()
            );
            es_ver
        };

        Ok(Self { gl, es_version })
    }

    /// Clear screen (fill with solid color)
    pub fn clear(&self, r: f32, g: f32, b: f32, a: f32) {
        unsafe {
            self.gl.clear_color(r, g, b, a);
            self.gl.clear(glow::COLOR_BUFFER_BIT);
        }
    }

    /// Set viewport
    pub fn set_viewport(&self, x: i32, y: i32, width: i32, height: i32) {
        unsafe {
            self.gl.viewport(x, y, width, height);
        }
    }

    /// Reference to glow context
    #[allow(dead_code)]
    pub fn gl(&self) -> &glow::Context {
        &self.gl
    }

    /// Get ES version
    #[allow(dead_code)]
    pub fn es_version(&self) -> GlEsVersion {
        self.es_version
    }
}
