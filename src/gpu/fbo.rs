//! Framebuffer Object (FBO) for dirty region rendering
//!
//! Caches rendered content and only updates dirty regions

use anyhow::{anyhow, Result};
use glow::HasContext;
use log::info;
use std::rc::Rc;

/// Vertex shader for FBO blit (full screen quad)
const BLIT_VERTEX_SHADER: &str = r#"#version 300 es
precision highp float;

// Full screen quad vertices (clip space)
const vec2 positions[4] = vec2[](
    vec2(-1.0, -1.0),
    vec2( 1.0, -1.0),
    vec2( 1.0,  1.0),
    vec2(-1.0,  1.0)
);

const vec2 texcoords[4] = vec2[](
    vec2(0.0, 0.0),
    vec2(1.0, 0.0),
    vec2(1.0, 1.0),
    vec2(0.0, 1.0)
);

out vec2 v_uv;

void main() {
    gl_Position = vec4(positions[gl_VertexID], 0.0, 1.0);
    v_uv = texcoords[gl_VertexID];
}
"#;

/// Fragment shader for FBO blit
const BLIT_FRAGMENT_SHADER: &str = r#"#version 300 es
precision highp float;

in vec2 v_uv;
uniform sampler2D u_texture;
out vec4 frag_color;

void main() {
    frag_color = texture(u_texture, v_uv);
}
"#;

/// FBO for caching rendered content
pub struct Fbo {
    framebuffer: glow::Framebuffer,
    texture: glow::Texture,
    width: u32,
    height: u32,
    blit: Rc<Blitter>,
}

// Both scroll targets use the same immutable screen-copy pipeline.
struct Blitter {
    blit_program: glow::Program,
    blit_vao: glow::VertexArray,
    u_texture: glow::UniformLocation,
}

/// Enable a scissor for a logical (rotated screen) rectangle, rounded out to
/// whole pixels, on a physical framebuffer of `width` x `height`.
pub fn scissor_logical(gl: &glow::Context, (x, y, w, h): (f32, f32, f32, f32),
                       rotation: u32, width: u32, height: u32) {
    let (x0, y0) = (x.floor() as i32, y.floor() as i32);
    let (x1, y1) = ((x+w).ceil() as i32, (y+h).ceil() as i32);
    let (w, h) = (x1-x0, y1-y0);
    let (fw, fh) = (width as i32, height as i32);
    let (sx, sy, sw, sh) = match rotation {
        90 => (fw - y1, fh - x1, h, w),
        180 => (fw - x1, y0, w, h),
        270 => (y0, x0, h, w),
        _ => (x0, fh - y1, w, h),
    };
    unsafe {
        gl.enable(glow::SCISSOR_TEST);
        gl.scissor(sx, sy, sw, sh);
    }
}

impl Fbo {
    /// Create FBO with specified size
    pub fn new(gl: &glow::Context, width: u32, height: u32) -> Result<Self> {
        Self::allocate(gl, width, height, None)
    }

    pub fn spare(&self, gl: &glow::Context) -> Result<Self> {
        Self::allocate(gl, self.width, self.height, Some(Rc::clone(&self.blit)))
    }

    fn allocate(gl: &glow::Context, width: u32, height: u32, shared: Option<Rc<Blitter>>) -> Result<Self> {
        unsafe {
            // Create texture for color attachment
            let texture = gl
                .create_texture()
                .map_err(|e| anyhow!("Failed to create FBO texture: {}", e))?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                width as i32,
                height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                None,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.bind_texture(glow::TEXTURE_2D, None);

            // Create framebuffer
            let framebuffer = gl
                .create_framebuffer()
                .map_err(|e| anyhow!("Failed to create FBO: {}", e))?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );

            // Check framebuffer status
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(framebuffer);
                gl.delete_texture(texture);
                return Err(anyhow!("FBO incomplete: status={}", status));
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);

            let blit = if let Some(blit) = shared {
                blit
            } else {
                let blit_program = compile_program(gl, BLIT_VERTEX_SHADER, BLIT_FRAGMENT_SHADER)?;
                let u_texture = gl.get_uniform_location(blit_program, "u_texture")
                    .ok_or_else(|| anyhow!("u_texture uniform not found"))?;
                let blit_vao = gl.create_vertex_array()
                    .map_err(|e| anyhow!("Failed to create blit VAO: {}", e))?;
                Rc::new(Blitter { blit_program, blit_vao, u_texture })
            };

            info!("FBO created: {}x{}", width, height);

            Ok(Self {
                framebuffer,
                texture,
                width,
                height,
                blit,
            })
        }
    }

    /// Bind FBO for rendering
    pub fn bind(&self, gl: &glow::Context) {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.framebuffer));
            gl.viewport(0, 0, self.width as i32, self.height as i32);
        }
    }

    /// Unbind FBO (return to default framebuffer)
    pub fn unbind(gl: &glow::Context) {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
    }

    /// Clear entire FBO
    pub fn clear(&self, gl: &glow::Context, r: f32, g: f32, b: f32, a: f32) {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.framebuffer));
            gl.clear_color(r, g, b, a);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
    }

    /// Clear a logical pane rectangle in physical framebuffer coordinates.
    pub fn clear_region(&self, gl: &glow::Context, x: f32, y: f32, w: f32, h: f32,
                        rotation: u32, color: (f32, f32, f32)) {
        scissor_logical(gl, (x, y, w, h), rotation, self.width, self.height);
        unsafe {
            gl.clear_color(color.0, color.1, color.2, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.disable(glow::SCISSOR_TEST);
        }
    }

    /// Experiment with scrolling between distinct buffers. The caller
    /// redraws the exposed rows and keeps both margins clear.
    pub(crate) fn copy_rows_up(&self, gl: &glow::Context, previous: &Self,
                               top: i32, height: i32, shift: i32) {
        assert_ne!(self.framebuffer, previous.framebuffer);
        assert_eq!(self.size(), previous.size());
        assert!(shift > 0 && shift < height && top >= 0 && top + height <= self.height as i32);
        let y = self.height as i32 - top;
        let w = self.width as i32;
        self.bind(gl);
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(previous.framebuffer));
            gl.blit_framebuffer(0, y - height, w, y - shift,
                                0, y - height + shift, w, y,
                                glow::COLOR_BUFFER_BIT, glow::NEAREST);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.framebuffer));
        }
    }

    /// Blit FBO to screen (default framebuffer)
    pub fn blit_to_screen(&self, gl: &glow::Context, screen_width: u32, screen_height: u32,
                          bands: Option<(u64, f32, f32)>) {
        unsafe {
            // Bind default framebuffer
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.viewport(0, 0, screen_width as i32, screen_height as i32);

            // Disable blending to fully replace screen content
            gl.disable(glow::BLEND);

            // Use blit shader
            gl.use_program(Some(self.blit.blit_program));
            gl.uniform_1_i32(Some(&self.blit.u_texture), 0);

            // Bind FBO texture
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));

            // Draw full screen quad
            gl.bind_vertex_array(Some(self.blit.blit_vao));
            if let Some((mut rows, margin, step)) = bands {
                gl.enable(glow::SCISSOR_TEST);
                while rows != 0 {
                    let start = rows.trailing_zeros();
                    let end = start + (rows >> start).trailing_ones();
                    let top = (margin + (start as f32 - 1.) * step).floor().max(0.) as i32;
                    let bottom = (margin + (end as f32 + 1.) * step).ceil().min(screen_height as f32) as i32;
                    gl.scissor(0, screen_height as i32 - bottom, screen_width as i32, bottom - top);
                    gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4);
                    rows &= u64::MAX.checked_shl(end).unwrap_or(0);
                }
                gl.disable(glow::SCISSOR_TEST);
            } else {
                gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4);
            }

            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);

            // Re-enable blending for subsequent rendering (cursors, overlays)
            gl.enable(glow::BLEND);
        }
    }

    /// Resize FBO
    #[allow(dead_code)]
    pub fn resize(&mut self, gl: &glow::Context, width: u32, height: u32) -> Result<()> {
        if width == self.width && height == self.height {
            return Ok(());
        }

        unsafe {
            // Resize texture
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                width as i32,
                height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                None,
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
        }

        self.width = width;
        self.height = height;
        info!("FBO resized: {}x{}", width, height);

        Ok(())
    }

    /// Get FBO size
    #[allow(dead_code)]
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Release resources
    pub fn destroy(self, gl: &glow::Context) {
        unsafe {
            gl.delete_framebuffer(self.framebuffer);
            gl.delete_texture(self.texture);
            if let Ok(blit) = Rc::try_unwrap(self.blit) {
                gl.delete_program(blit.blit_program);
                gl.delete_vertex_array(blit.blit_vao);
            }
        }
    }
}

/// Compile shader program
fn compile_program(
    gl: &glow::Context,
    vertex_src: &str,
    fragment_src: &str,
) -> Result<glow::Program> {
    unsafe {
        let vs = compile_shader(gl, glow::VERTEX_SHADER, vertex_src)?;
        let fs = compile_shader(gl, glow::FRAGMENT_SHADER, fragment_src)?;

        let program = gl
            .create_program()
            .map_err(|e| anyhow!("Failed to create program (fbo): {}", e))?;

        gl.attach_shader(program, vs);
        gl.attach_shader(program, fs);
        gl.link_program(program);

        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            gl.delete_shader(vs);
            gl.delete_shader(fs);
            return Err(anyhow!("Shader link failed (fbo): {}", log));
        }

        gl.delete_shader(vs);
        gl.delete_shader(fs);

        Ok(program)
    }
}

/// Compile individual shader
fn compile_shader(gl: &glow::Context, shader_type: u32, source: &str) -> Result<glow::Shader> {
    unsafe {
        let shader = gl
            .create_shader(shader_type)
            .map_err(|e| anyhow!("Failed to create shader (fbo): {}", e))?;

        gl.shader_source(shader, source);
        gl.compile_shader(shader);

        if !gl.get_shader_compile_status(shader) {
            let log = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            let type_name = match shader_type {
                glow::VERTEX_SHADER => "vertex",
                glow::FRAGMENT_SHADER => "fragment",
                _ => "unknown",
            };
            return Err(anyhow!(
                "{} shader compile failed (fbo): {}",
                type_name,
                log
            ));
        }

        Ok(shader)
    }
}

/// Up to 64 groups of rows, tracked across four successful EGL swaps.
/// Include the cursor from the last use of the buffer even if no cells
/// changed. An unknown age or incomplete history requires a full copy.
#[derive(Default)]
pub struct BlitHistory([u64; 4]);

impl BlitHistory {
    pub fn record(&mut self, age: usize, rows: u64) -> Option<u64> {
        let history = self.0;
        self.0.rotate_right(1);
        self.0[0] = rows;
        let prior = history.get(..age)?;
        if prior.is_empty() || prior.contains(&0) { return None; }
        let mask = prior.iter().fold(rows, |acc, old| acc | old);
        // Join runs separated by one or two rows (glyph overhang).
        let expanded = mask | (mask << 1) | (mask >> 1);
        let merged = mask | (expanded & (expanded << 1) & (expanded >> 1));
        let runs = (merged & !(merged << 1)).count_ones();
        (runs <= 4).then_some(merged)
    }
}

#[test]
fn blit_history_includes_old_cursors_and_ignores_unknown_buffers() {
    let mut history = BlitHistory::default();
    assert_eq!(history.record(0, 1), None);
    assert_eq!(history.record(2, 1 << 63), None);
    assert_eq!(history.record(2, 2), Some((1 << 63) | 3));
    assert_eq!(history.record(1, 16), Some(30));
    assert_eq!(history.record(4, 4), Some((1 << 63) | 31));
    assert_eq!(history.record(5, 1), None);
    assert_eq!(history.record(1, 0x111111), None);
}
