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
pub struct Blitter {
    blit_program: glow::Program,
    blit_vao: glow::VertexArray,
    u_texture: glow::UniformLocation,
    narrow_bands: bool,
}

/// Enable a scissor for a logical (rotated screen) rectangle, rounded out to
/// whole pixels, on a physical framebuffer of `width` x `height`.
pub fn scissor_logical(gl: &glow::Context, (x, y, w, h): (f32, f32, f32, f32),
                       rotation: u32, width: u32, height: u32) {
    unsafe { gl.enable(glow::SCISSOR_TEST); }
    set_scissor(gl, (x, y, w, h), rotation, width, height);
}

fn set_scissor(gl: &glow::Context, (x, y, w, h): (f32, f32, f32, f32),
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
        gl.scissor(sx, sy, sw.max(0), sh.max(0));
    }
}

impl Blitter {
    pub fn destroy(self: Rc<Self>, gl: &glow::Context) {
        if let Ok(blit) = Rc::try_unwrap(self) {
            // SAFETY: the last owner releases both names on their current context.
            unsafe {
                gl.delete_program(blit.blit_program);
                gl.delete_vertex_array(blit.blit_vao);
            }
        }
    }

    pub fn new(gl: &glow::Context) -> Result<Rc<Self>> {
        // SAFETY: the caller owns the current GL context.
        unsafe {
            let blit_program = super::shader::compile_program(gl, ["blit_vs", "blit_fs", "blit_link"], BLIT_VERTEX_SHADER, BLIT_FRAGMENT_SHADER)?;
            let cleanup = super::Cleanup::new(|| gl.delete_program(blit_program));
            let u_texture = gl.get_uniform_location(blit_program, "u_texture")
                .ok_or_else(|| anyhow!("u_texture uniform not found"))?;
            let blit_vao = gl.create_vertex_array()
                .map_err(|e| anyhow!("Failed to create blit VAO: {}", e))?;
            cleanup.disarm();
            let narrow_bands = gl.get_parameter_string(glow::RENDERER).starts_with("llvmpipe");
            Ok(Rc::new(Self { blit_program, blit_vao, u_texture, narrow_bands }))
        }
    }
}

impl Fbo {
    #[cfg(test)]
    /// Create FBO with specified size
    pub fn new(gl: &glow::Context, width: u32, height: u32) -> Result<Self> {
        Self::allocate(gl, width, height, None)
    }

    /// Create with a pipeline compiled earlier, if there is one.
    pub fn new_with(gl: &glow::Context, width: u32, height: u32, blit: Option<&Rc<Blitter>>) -> Result<Self> {
        Self::allocate(gl, width, height, blit.cloned())
    }

    pub fn blitter(&self) -> &Rc<Blitter> { &self.blit }

    pub fn spare(&self, gl: &glow::Context) -> Result<Self> {
        self.with_size(gl, self.width, self.height)
    }

    /// A new attachment in the same context can share the blit program
    /// and vertex array even when the physical output dimensions change.
    pub fn with_size(&self, gl: &glow::Context, width: u32, height: u32) -> Result<Self> {
        Self::allocate(gl, width, height, Some(Rc::clone(&self.blit)))
    }

    fn allocate(gl: &glow::Context, width: u32, height: u32, shared: Option<Rc<Blitter>>) -> Result<Self> {
        unsafe {
            // Create texture for color attachment
            let texture = gl
                .create_texture()
                .map_err(|e| anyhow!("Failed to create FBO texture: {}", e))?;
            let cleanup_texture = super::Cleanup::new(|| gl.delete_texture(texture));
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
            let cleanup_fbo = super::Cleanup::new(|| gl.delete_framebuffer(framebuffer));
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
                return Err(anyhow!("FBO incomplete: status={}", status));
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);

            let blit = if let Some(blit) = shared {
                blit
            } else {
                Blitter::new(gl)?
            };

            cleanup_fbo.disarm();
            cleanup_texture.disarm();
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

    /// Clear disjoint logical regions of the bound pane without toggling
    /// the scissor or setting the same clear color between bands.
    pub fn clear_regions(&self, gl: &glow::Context, regions: impl IntoIterator<Item = (f32, f32, f32, f32)>,
                         rotation: u32, color: (f32, f32, f32)) {
        let mut regions = regions.into_iter();
        let Some(first) = regions.next() else { return };
        // SAFETY: the caller owns the current GL context and bound target.
        unsafe {
            gl.enable(glow::SCISSOR_TEST);
            gl.clear_color(color.0, color.1, color.2, 1.0);
            for rect in std::iter::once(first).chain(regions) {
                set_scissor(gl, rect, rotation, self.width, self.height);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            gl.disable(glow::SCISSOR_TEST);
        }
    }

    /// Copy a part of another buffer, `shift` pixels up or, if negative,
    /// down. The caller redraws what this exposes. A single pane clears its
    /// margins, which can hold ink from an older frame or rows from a grid
    /// with another font size. Without a color, the rest is copied in place.
    pub(crate) fn copy_rows(&self, gl: &glow::Context, previous: &Self,
                            (x, top, width, height): (i32, i32, i32, i32), shift: i32,
                            margin_color: Option<(f32, f32, f32)>) {
        assert_ne!(self.framebuffer, previous.framebuffer);
        assert_eq!(self.size(), previous.size());
        assert!(shift != 0 && shift.abs() < height && top >= 0 && top + height <= self.height as i32);
        // GL counts from the bottom. Clip the source and the target alike.
        let y = self.height as i32 - top;
        let (below, above) = (y - height, y);
        let (from, to) = (below.max(below - shift), above.min(above - shift));
        let (w, h) = (self.width as i32, self.height as i32);
        self.bind(gl);
        if let Some(color) = margin_color {
            let bottom = (top + height) as f32;
            self.clear_regions(gl, [
                (0., 0., w as f32, top as f32),
                (0., bottom, w as f32, h as f32 - bottom),
            ], 0, color);
        }
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(previous.framebuffer));
            if margin_color.is_none() {
                gl.blit_framebuffer(0, 0, w, h, 0, 0, w, h, glow::COLOR_BUFFER_BIT, glow::NEAREST);
            }
            gl.blit_framebuffer(x, from, x + width, to, x, from + shift, x + width, to + shift,
                                glow::COLOR_BUFFER_BIT, glow::NEAREST);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.framebuffer));
        }
    }

    /// Blit FBO to screen (default framebuffer)
    pub fn blit_to_screen(&self, gl: &glow::Context, screen_width: u32, screen_height: u32,
                          bands: Option<(BlitDamage, f32, f32)>) {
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
            let bands = bands.and_then(|(damage, margin, step)| {
                damage.limit(self.blit.narrow_bands, step, screen_height).map(|d| (d, margin, step))
            });
            if let Some((BlitDamage { mut rows, pointer }, margin, step)) = bands {
                gl.enable(glow::SCISSOR_TEST);
                // Restore the software pointer left in this particular back
                // buffer, including any part in the margins outside the grid.
                if let Some([x, y, w, h]) = pointer {
                    gl.scissor(x, screen_height as i32 - y - h, w, h);
                    gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4);
                }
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
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Release resources
    pub fn destroy(self, gl: &glow::Context) {
        unsafe {
            gl.delete_framebuffer(self.framebuffer);
            gl.delete_texture(self.texture);
        }
        self.blit.destroy(gl);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlitDamage {
    pub rows: u64,
    pub pointer: Option<[i32; 4]>,
}

impl BlitDamage {
    fn limit(self, narrow_bands: bool, step: f32, height: u32) -> Option<Self> {
        let runs = (self.rows & !(self.rows << 1)).count_ones();
        if runs <= 4 { return Some(self); }
        // Only llvmpipe benefited from one scissor spanning scattered rows.
        // Include both overhang rows when checking the half-screen budget.
        let first = self.rows.trailing_zeros();
        let last = self.rows.leading_zeros();
        if !narrow_bands || (66 - first - last) as f32 * step > height as f32 * 0.5 {
            return None;
        }
        let rows = (u64::MAX << first) & (u64::MAX >> last);
        Some(Self { rows, ..self })
    }
}

/// Up to 64 groups of rows across four successful EGL swaps. Include
/// changed rows since the buffer was used, but only its own old overlays.
#[derive(Default)]
pub struct BlitHistory([Option<(BlitDamage, u64)>; 4]);

impl BlitHistory {
    pub fn record(&mut self, age: usize, dirty: u64, cursor: u64, pointer: Option<[i32; 4]>) -> Option<BlitDamage> {
        let history = self.0;
        self.0.rotate_right(1);
        self.0[0] = Some((BlitDamage { rows: cursor, pointer }, dirty));
        let (old, newer) = history.get(..age)?.split_last()?;
        let old = old.as_ref()?.0;
        let mut mask = dirty | cursor | old.rows;
        for frame in newer {
            mask |= frame.as_ref()?.1;
        }
        // Join runs separated by one or two rows (glyph overhang).
        let expanded = mask | (mask << 1) | (mask >> 1);
        let merged = mask | (expanded & (expanded << 1) & (expanded >> 1));
        Some(BlitDamage { rows: merged, pointer: old.pointer })
    }
}

#[test]
fn blit_history_includes_old_cursors_and_ignores_unknown_buffers() {
    let mut history = BlitHistory::default();
    let edge = Some([-4, -3, 12, 14]);
    assert_eq!(history.record(0, 1, 2, edge), None);
    assert_eq!(history.record(2, 1 << 63, 1 << 48, Some([20, 30, 8, 9])), None);
    // Row 0 was already painted in this buffer. The intervening pointer
    // and text cursor were drawn in a different buffer.
    assert_eq!(history.record(2, 4, 8, None),
        Some(BlitDamage { rows: (1 << 63) | 14, pointer: edge }));
    assert_eq!(history.record(1, 0, 64, None).unwrap().rows, 120);
    assert_eq!(history.record(4, 0, 8, None).unwrap().pointer, edge);
    assert_eq!(history.record(5, 0, 1, None), None);
    let scattered = history.record(1, 0x111111, 1, None).unwrap();
    assert_eq!(scattered.limit(false, 20., 1080), None);
    assert_eq!(scattered.limit(true, 20., 768), None);
    assert_eq!(scattered.limit(true, 20., 1080).unwrap().rows, 0x1fffff);
}

#[test]
fn scattered_band_keeps_the_old_pointer_and_both_edge_rows() {
    let pointer = Some([1, 2, 3, 4]);
    for shift in [0, 47] {
        let damage = BlitDamage { rows: 0x11111 << shift, pointer };
        assert_eq!(damage.limit(true, 20., 760), Some(BlitDamage { rows: 0x1ffff << shift, pointer }));
        assert_eq!(damage.limit(true, 20., 759), None);
        assert_eq!(damage.limit(false, 20., 760), None);
    }
    let four = BlitDamage { rows: 0x1111, pointer };
    assert_eq!(four.limit(true, 20., 200), Some(four));
}
