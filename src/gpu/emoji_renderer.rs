//! Emoji renderer
//!
//! Draws color emoji from RGBA texture

use anyhow::{anyhow, Result};
use glow::HasContext;
use log::info;

use crate::font::emoji::EmojiAtlas;

/// Vertex shader for emoji rendering (GLSL ES 3.00)
const EMOJI_VERTEX_SHADER: &str = r#"#version 300 es
precision highp float;

layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;

uniform mat4 u_projection;
uniform sampler2D u_texture;

out vec2 v_uv;

void main() {
    gl_Position = u_projection * vec4(a_pos, 0.0, 1.0);
    // Cached UVs use the square packing limit even when the texture grows.
    vec2 atlas = vec2(textureSize(u_texture, 0));
    v_uv = a_uv * vec2(1.0, atlas.x / atlas.y);
}
"#;

/// Fragment shader for emoji rendering
/// Samples from SRGB8_ALPHA8 texture (automatically linearized)
const EMOJI_FRAGMENT_SHADER: &str = r#"#version 300 es
precision highp float;

in vec2 v_uv;

uniform sampler2D u_texture;

out vec4 frag_color;

// Linear -> sRGB conversion (for framebuffer output)
float linear_to_srgb(float c) {
    return c <= 0.0031308 ? c * 12.92 : 1.055 * pow(c, 1.0/2.4) - 0.055;
}

vec4 tap(vec2 uv) {
    return textureLod(u_texture, uv, 0.0);
}

vec4 downsample() {
    vec2 size = vec2(textureSize(u_texture, 0));
    vec2 span = max(fwidth(v_uv) * size, vec2(0.0001));
    // A glyph drawn at its natural cell height covers exactly two
    // texels on each axis, centered on the bilinear sample.
    if (all(lessThan(abs(span - 2.0), vec2(0.001)))) {
        return tap(v_uv);
    }
    if (all(lessThan(abs(span - 4.0), vec2(0.001)))) {
        vec2 d = 1.0 / size;
        return 0.25 * (tap(v_uv + d) + tap(v_uv - d)
                     + tap(v_uv + vec2(d.x, -d.y)) + tap(v_uv - vec2(d.x, -d.y)));
    }

    vec2 start = v_uv * size - 0.5 * span;
    vec2 first = floor(start) + 0.5;
    // Group adjacent source texels in pairs. Each bilinear sample
    // represents its covered area, including fractional border texels.
    vec2 a = min(span, 2.0 - fract(start));
    vec2 b = min(span - a, 2.0);
    vec2 c = span - a - b;
    vec2 lo = (first + max(1.0 - (1.0 - fract(start)) / a, 0.0)) / size;
    vec2 mid = (first + 3.0 - 1.0 / max(b, 1.0)) / size;
    // If more than two texels remain in the last group, sample its center.
    vec2 hi = (first + max(5.0 - 1.0 / max(c, 1.0), 3.5 + 0.5 * c)) / size;
    // With very narrow cells, six texels may no longer cover a pixel.
    // Distribute samples symmetrically over that larger footprint.
    if (max(span.x, span.y) > 6.001) {
        lo = v_uv - span / (size * 3.0);
        mid = v_uv;
        hi = v_uv + span / (size * 3.0);
        a = b = c = span / 3.0;
    }
    a /= span;
    b /= span;
    c /= span;
    vec4 sum = a.y * (a.x * tap(lo) + b.x * tap(vec2(mid.x, lo.y)))
             + b.y * (a.x * tap(vec2(lo.x, mid.y)) + b.x * tap(mid));
    // Two-cell emoji usually need only four taps.
    if (max(c.x, c.y) > 0.0) {
        sum += c.x * (a.y * tap(vec2(hi.x, lo.y)) + b.y * tap(vec2(hi.x, mid.y)))
             + c.y * (a.x * tap(vec2(lo.x, hi.y)) + b.x * tap(vec2(mid.x, hi.y))
                    + c.x * tap(hi));
    }
    return sum;
}

void main() {
    vec4 texel = downsample();
    // Premultiplied in linear light, see EmojiAtlas::add_glyph.
    if (texel.a == 0.0) discard;
    vec3 linear_color = min(texel.rgb / texel.a, 1.0);

    // Increase saturation slightly for vibrancy
    float luma = dot(linear_color, vec3(0.2126, 0.7152, 0.0722));
    linear_color = mix(vec3(luma), linear_color, 1.1);
    linear_color = clamp(linear_color, 0.0, 1.0);

    // Convert linear -> sRGB (framebuffer doesn't support sRGB)
    vec3 srgb_color = vec3(
        linear_to_srgb(linear_color.r),
        linear_to_srgb(linear_color.g),
        linear_to_srgb(linear_color.b)
    );

    frag_color = vec4(srgb_color, texel.a);
}
"#;

use super::{INDICES_PER_QUAD, VERTICES_PER_QUAD};

/// Vertex data: position(2) + UV(2) = 4 floats
const VERTEX_FLOATS: usize = 4;
// Grow the index buffer only for dense screens. Streaming a new VBO for
// every 1024 emoji is expensive on drivers that synchronize each upload.
const INITIAL_BATCH: usize = 1024;
const LARGE_BATCH: usize = 8192;
const _: () = assert!(LARGE_BATCH * VERTICES_PER_QUAD <= u16::MAX as usize);

/// The emoji VAO and its element buffer must be bound.
fn upload_indices(gl: &glow::Context, count: usize) {
    let mut indices = Vec::with_capacity(count * INDICES_PER_QUAD);
    for i in 0..count as u16 {
        let base = i * 4;
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    // SAFETY: the caller owns the current context and the bound EBO.
    unsafe {
        gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytemuck_cast_slice(&indices), glow::STATIC_DRAW);
    }
}

/// Emoji shader
struct EmojiShader {
    program: glow::Program,
    u_projection: glow::UniformLocation,
    u_texture: glow::UniformLocation,
}

impl EmojiShader {
    fn new(gl: &glow::Context) -> Result<Self> {
        let program = super::shader::compile_program(gl, ["emoji_vs", "emoji_fs", "emoji_link"], EMOJI_VERTEX_SHADER, EMOJI_FRAGMENT_SHADER)?;
        let cleanup = super::program_cleanup(gl, program);

        let u_projection = unsafe {
            gl.get_uniform_location(program, "u_projection")
                .ok_or_else(|| anyhow!("u_projection uniform not found (emoji)"))?
        };
        let u_texture = unsafe {
            gl.get_uniform_location(program, "u_texture")
                .ok_or_else(|| anyhow!("u_texture uniform not found (emoji)"))?
        };

        cleanup.disarm();
        Ok(Self {
            program,
            u_projection,
            u_texture,
        })
    }

    fn bind(&self, gl: &glow::Context) {
        unsafe {
            gl.use_program(Some(self.program));
        }
    }

    fn set_projection(&self, gl: &glow::Context, matrix: &[f32; 16]) {
        unsafe {
            gl.uniform_matrix_4_f32_slice(Some(&self.u_projection), false, matrix);
        }
    }

    fn set_texture_unit(&self, gl: &glow::Context, unit: i32) {
        unsafe {
            gl.uniform_1_i32(Some(&self.u_texture), unit);
        }
    }

    fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_program(self.program);
        }
    }
}

/// Emoji renderer
pub struct EmojiRenderer {
    shader: EmojiShader,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    ebo: glow::Buffer,
    /// Vertex buffer (CPU side)
    vertices: Vec<f32>,
    /// Current character count in buffer
    glyph_count: usize,
    batch_size: usize,
    rotation: u32,
}

impl EmojiRenderer {
    /// Create EmojiRenderer
    pub fn new(gl: &glow::Context) -> Result<Self> {
        let shader = EmojiShader::new(gl)?;
        let (vao, vbo, ebo) = super::indexed_buffers(gl).inspect_err(|_| shader.destroy(gl))?;

        unsafe {
            // VAO
            gl.bind_vertex_array(Some(vao));

            // VBO
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));

            // EBO
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));

            upload_indices(gl, INITIAL_BATCH);

            // Set vertex attributes
            let stride = (VERTEX_FLOATS * 4) as i32;

            // a_pos: location=0, vec2
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);

            // a_uv: location=1, vec2
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, stride, 8);

            gl.bind_vertex_array(None);

            info!("EmojiRenderer initialized");

            Ok(Self {
                shader,
                vao,
                vbo,
                ebo,
                vertices: Vec::with_capacity(INITIAL_BATCH * VERTICES_PER_QUAD * VERTEX_FLOATS),
                glyph_count: 0,
                batch_size: INITIAL_BATCH,
                rotation: 0,
            })
        }
    }

    pub fn set_rotation(&mut self, rotation: u32) {
        self.rotation = rotation;
    }

    /// Clear buffer
    pub fn begin(&mut self) {
        self.vertices.clear();
        self.glyph_count = 0;
    }

    /// Add emoji to draw buffer
    pub fn push_emoji(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        uv_x: f32,
        uv_y: f32,
        uv_w: f32,
        uv_h: f32,
    ) {
        // Round to integer pixels
        let x = x.round();
        let y = y.round();
        let w = width.round();
        let h = height.round();

        let u0 = uv_x;
        let v0 = uv_y;
        let u1 = uv_x + uv_w;
        let v1 = uv_y + uv_h;

        // 4 vertices in one extend (reduces function call overhead)
        #[rustfmt::skip]
        self.vertices.extend_from_slice(&[
            x,     y,     u0, v0,  // top-left
            x + w, y,     u1, v0,  // top-right
            x + w, y + h, u1, v1,  // bottom-right
            x,     y + h, u0, v1,  // bottom-left
        ]);

        self.glyph_count += 1;
    }

    /// Flush buffer and draw
    pub fn flush(
        &mut self,
        gl: &glow::Context,
        emoji_atlas: &EmojiAtlas,
        screen_width: u32,
        screen_height: u32,
    ) {
        if self.glyph_count == 0 {
            return;
        }

        let texture = match emoji_atlas.texture() {
            Some(t) => t,
            None => return,
        };

        unsafe {
            // Enable blending
            gl.enable(glow::BLEND);
            // Preserve premultiplied coverage on transparent KMS foregrounds.
            gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA,
                                   glow::ONE, glow::ONE_MINUS_SRC_ALPHA);

            // Bind shader
            self.shader.bind(gl);

            // Set orthographic projection matrix (rotation-aware)
            let projection = super::shader::ortho_projection_rotated(
                screen_width as f32,
                screen_height as f32,
                self.rotation,
            );
            self.shader.set_projection(gl, &projection);
            self.shader.set_texture_unit(gl, 0);

            // Bind texture
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));

            // Bind VAO
            gl.bind_vertex_array(Some(self.vao));

            if self.batch_size < LARGE_BATCH && self.glyph_count > self.batch_size {
                upload_indices(gl, LARGE_BATCH);
                self.batch_size = LARGE_BATCH;
            }

            // Upload and draw in batches the index buffer covers
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            for batch in self.vertices.chunks(self.batch_size * VERTICES_PER_QUAD * VERTEX_FLOATS) {
                let vertex_bytes = bytemuck_cast_slice(batch);
                // Fresh storage each upload: the previous draw may still read the old one.
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, vertex_bytes, glow::STREAM_DRAW);
                let quads = batch.len() / (VERTICES_PER_QUAD * VERTEX_FLOATS);
                let index_count = (quads * INDICES_PER_QUAD) as i32;
                gl.draw_elements(glow::TRIANGLES, index_count, glow::UNSIGNED_SHORT, 0);
            }

            gl.bind_vertex_array(None);
            gl.disable(glow::BLEND);
        }
    }

    /// Release resources
    pub fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.vbo);
            gl.delete_buffer(self.ebo);
        }
        self.shader.destroy(gl);
    }
}

use super::bytemuck_cast_slice;
