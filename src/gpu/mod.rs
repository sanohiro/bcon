//! GPU rendering with OpenGL ES
//!
//! Handles:
//! - GBM device/surface creation
//! - EGL context creation (GBM platform)
//! - OpenGL ES rendering

use glow::HasContext;

pub mod context;
pub mod emoji_renderer;
pub mod fbo;
pub mod image_renderer;
pub mod lcd_renderer;
pub mod lcd_renderer_instanced;
pub mod renderer;
pub mod shader;
pub mod ui_renderer;

pub use context::{EglContext, GbmDevice, GbmSurface, GlRenderer};
pub use emoji_renderer::EmojiRenderer;
pub use fbo::{Blitter, Fbo};
pub use image_renderer::{image_key, ImageRenderer};
#[allow(unused_imports)]
pub use lcd_renderer::LcdTextRenderer;
#[allow(unused_imports)]
pub use lcd_renderer_instanced::LcdTextRendererInstanced;
pub use renderer::CurlyRenderer;
pub use ui_renderer::UiRenderer;

// ============================================================================
// Common GPU Constants
// ============================================================================

/// Vertices per quad (two triangles sharing two vertices)
pub const VERTICES_PER_QUAD: usize = 4;

/// Indices per quad (two triangles = 6 indices)
pub const INDICES_PER_QUAD: usize = 6;

/// Maximum quads for text renderers (supports 4K: ~240x135 cells)
pub const MAX_TEXT_QUADS: usize = 32768;

/// # Safety
/// Every byte must be initialized, including any padding, and immutable while borrowed.
unsafe trait GpuBytes: Copy {}
// SAFETY: scalar numbers and byte arrays contain no padding or interior mutability.
unsafe impl GpuBytes for f32 {}
unsafe impl GpuBytes for u16 {}
unsafe impl GpuBytes for u32 {}
unsafe impl GpuBytes for [u8; 4] {}

fn bytemuck_cast_slice<T: GpuBytes>(slice: &[T]) -> &[u8] {
    unsafe {
        std::slice::from_raw_parts(
            slice.as_ptr() as *const u8,
            std::mem::size_of_val(slice),
        )
    }
}

/// Release GPU resources while their context is still current.
/// Disarm once the owner can take over normal destruction.
struct Cleanup<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Cleanup<F> {
    fn new(cleanup: F) -> Self {
        Self(Some(cleanup))
    }

    fn disarm(mut self) {
        self.0.take();
    }
}

impl<F: FnOnce()> Drop for Cleanup<F> {
    fn drop(&mut self) {
        if let Some(cleanup) = self.0.take() {
            cleanup();
        }
    }
}

fn program_cleanup(gl: &glow::Context, program: glow::Program) -> Cleanup<impl FnOnce() + '_> {
    // SAFETY: held only during setup, before the linked program changes owners.
    Cleanup::new(move || unsafe { gl.delete_program(program) })
}

fn vertex_buffers(gl: &glow::Context) -> anyhow::Result<(glow::VertexArray, glow::Buffer)> {
    // SAFETY: renderer setup runs on the thread with the current GL context.
    unsafe {
        let vao = gl.create_vertex_array().map_err(|e| anyhow::anyhow!("VAO creation failed: {e}"))?;
        let cleanup = Cleanup::new(|| gl.delete_vertex_array(vao));
        let vbo = gl.create_buffer().map_err(|e| anyhow::anyhow!("VBO creation failed: {e}"))?;
        cleanup.disarm();
        Ok((vao, vbo))
    }
}

fn indexed_buffers(gl: &glow::Context) -> anyhow::Result<(glow::VertexArray, glow::Buffer, glow::Buffer)> {
    let (vao, vbo) = vertex_buffers(gl)?;
    // SAFETY: these names belong to the same current context.
    unsafe {
        let ebo = gl.create_buffer().map_err(|e| {
            gl.delete_buffer(vbo);
            gl.delete_vertex_array(vao);
            anyhow::anyhow!("EBO creation failed: {e}")
        })?;
        Ok((vao, vbo, ebo))
    }
}

#[test]
fn partial_setup_rolls_back_in_reverse_order() {
    use std::cell::RefCell;
    let freed = RefCell::new(Vec::new());
    let setup = |fail| -> Result<(), ()> {
        let first = Cleanup::new(|| freed.borrow_mut().push(1));
        let second = Cleanup::new(|| freed.borrow_mut().push(2));
        if fail { return Err(()); }
        second.disarm();
        first.disarm();
        Ok(())
    };
    setup(false).unwrap();
    assert!(freed.borrow().is_empty());
    assert!(setup(true).is_err());
    assert_eq!(*freed.borrow(), [2, 1]);
}

/// Objects created together in one context, before or after attaching its window.
pub struct Renderers {
    pub text: LcdTextRendererInstanced,
    pub ui: UiRenderer,
    pub image: ImageRenderer,
    pub emoji: EmojiRenderer,
    pub curly: CurlyRenderer,
}

impl Renderers {
    pub fn new(gl: &glow::Context, mode: crate::font::freetype::LcdMode) -> anyhow::Result<Self> {
        use anyhow::Context;
        use crate::latency::startup_mark;

        log::info!("Compiling GPU shaders...");
        startup_mark("lcd_start");
        let text = LcdTextRendererInstanced::new(gl, mode).context("Failed to initialize LCD text renderer")?;
        let clean_text = Cleanup::new(|| text.destroy(gl));
        startup_mark("ui_start");
        let ui = UiRenderer::new(gl).context("Failed to initialize UI renderer")?;
        let clean_ui = Cleanup::new(|| ui.destroy(gl));
        startup_mark("image_start");
        let mut image = ImageRenderer::new(gl).context("Failed to initialize image renderer")?;
        let clean_image = Cleanup::new(|| image.destroy(gl));
        startup_mark("emoji_start");
        let emoji = EmojiRenderer::new(gl).context("Failed to initialize emoji renderer")?;
        let clean_emoji = Cleanup::new(|| emoji.destroy(gl));
        startup_mark("curly_start");
        let curly = CurlyRenderer::new(gl).context("Failed to initialize curly renderer")?;
        clean_emoji.disarm();
        clean_image.disarm();
        clean_ui.disarm();
        clean_text.disarm();
        startup_mark("renderers_ready");
        Ok(Self { text, ui, image, emoji, curly })
    }
}
