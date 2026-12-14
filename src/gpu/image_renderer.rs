//! Image renderer
//!
//! Draw RGBA images (e.g., Sixel) on GPU.

use std::collections::HashMap;

use anyhow::{anyhow, Result};
use glow::HasContext;
use log::info;

use crate::terminal::TerminalImage;

/// Image drawing vertex shader (GLSL ES 3.00)
const IMAGE_VERTEX_SHADER: &str = r#"#version 300 es
precision mediump float;

layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;

uniform mat4 u_projection;

out vec2 v_uv;

void main() {
    gl_Position = u_projection * vec4(a_pos, 0.0, 1.0);
    v_uv = a_uv;
}
"#;

/// Image drawing fragment shader
const IMAGE_FRAGMENT_SHADER: &str = r#"#version 300 es
precision mediump float;

in vec2 v_uv;

uniform sampler2D u_image;

out vec4 frag_color;

void main() {
    frag_color = texture(u_image, v_uv);
}
"#;

use super::{INDICES_PER_QUAD, VERTICES_PER_QUAD};

/// Per-vertex data: position(2) + UV(2) = 4 floats
const VERTEX_FLOATS: usize = 4;
/// Maximum images per batch
const MAX_IMAGES: usize = 64;
/// Maximum cached textures (LRU eviction when exceeded)
const MAX_CACHED_TEXTURES: usize = 128;
const MAX_TEXTURE_BYTES: usize = 512 * 1024 * 1024;

#[derive(Clone, Copy)]
struct CachedTexture {
    size: (u32, u32),
    dirty: bool,
    texture: glow::Texture,
    generation: u64,
    bytes: usize,
}

impl CachedTexture {
    fn bind(&mut self, gl: &glow::Context, image: &TerminalImage) {
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            if self.dirty {
                crate::latency::video(crate::latency::VideoStage::Upload, || {
                    gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, image.width as i32,
                        image.height as i32, glow::RGBA, glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(image.current_frame_data()));
                });
                self.dirty = false;
            }
        }
    }
}

/// Image shader
struct ImageShader {
    program: glow::Program,
    u_projection: glow::UniformLocation,
    u_image: glow::UniformLocation,
}

impl ImageShader {
    fn new(gl: &glow::Context) -> Result<Self> {
        let program = compile_program(gl, IMAGE_VERTEX_SHADER, IMAGE_FRAGMENT_SHADER)?;

        let u_projection = unsafe {
            gl.get_uniform_location(program, "u_projection")
                .ok_or_else(|| anyhow!("u_projection uniform not found (image)"))?
        };
        let u_image = unsafe {
            gl.get_uniform_location(program, "u_image")
                .ok_or_else(|| anyhow!("u_image uniform not found"))?
        };

        Ok(Self {
            program,
            u_projection,
            u_image,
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

    fn set_image_unit(&self, gl: &glow::Context, unit: i32) {
        unsafe {
            gl.uniform_1_i32(Some(&self.u_image), unit);
        }
    }

    fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_program(self.program);
        }
    }
}

/// Image draw info (for batching)
#[derive(Clone, Copy)]
struct DrawCall {
    /// Texture key (pane-scoped: upper 32 bits = pane ID, lower 32 = image ID)
    key: u64,
    /// Draw X coordinate (pixels)
    x: f32,
    /// Draw Y coordinate (pixels)
    y: f32,
    /// Draw width (pixels)
    w: f32,
    /// Draw height (pixels)
    h: f32,
    /// UV coordinates (source rectangle within texture, 0.0-1.0)
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
}

/// Image renderer
///
/// Texture keys are u64 to support multiple panes with independent image ID spaces.
/// Use `image_key(pane_id, image_id)` to generate unique keys.
pub struct ImageRenderer {
    shader: ImageShader,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    ebo: glow::Buffer,
    /// Texture cache (key -> (texture, last_access_generation))
    textures: HashMap<u64, CachedTexture>,
    /// Bytes in active textures, excluding the retired allocation.
    texture_bytes: usize,
    /// At most one retired allocation, available only during this render.
    retired: Option<CachedTexture>,
    /// Monotonic generation counter for LRU tracking
    generation: u64,
    /// Draw queue
    draw_queue: Vec<DrawCall>,
    rotation: u32,
    /// GL_MAX_TEXTURE_SIZE: larger images cannot be uploaded
    max_texture_size: u32,
}

/// Generate a unique texture key from pane ID and image ID.
/// Upper 32 bits = pane ID, lower 32 bits = image ID.
pub fn image_key(pane_id: u32, image_id: u32) -> u64 {
    ((pane_id as u64) << 32) | (image_id as u64)
}

impl ImageRenderer {
    /// Create ImageRenderer
    pub fn new(gl: &glow::Context) -> Result<Self> {
        let shader = ImageShader::new(gl)?;

        unsafe {
            // VAO
            let vao = gl
                .create_vertex_array()
                .map_err(|e| anyhow!("Failed to create VAO (image): {}", e))?;
            gl.bind_vertex_array(Some(vao));

            // VBO
            let vbo = gl
                .create_buffer()
                .map_err(|e| anyhow!("Failed to create VBO (image): {}", e))?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            let vbo_size = MAX_IMAGES * VERTICES_PER_QUAD * VERTEX_FLOATS * 4;
            gl.buffer_data_size(glow::ARRAY_BUFFER, vbo_size as i32, glow::DYNAMIC_DRAW);

            // EBO
            let ebo = gl
                .create_buffer()
                .map_err(|e| anyhow!("Failed to create EBO (image): {}", e))?;
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));

            // Pre-generate index data
            let mut indices: Vec<u16> = Vec::with_capacity(MAX_IMAGES * INDICES_PER_QUAD);
            for i in 0..MAX_IMAGES as u16 {
                let base = i * 4;
                indices.push(base);
                indices.push(base + 1);
                indices.push(base + 2);
                indices.push(base);
                indices.push(base + 2);
                indices.push(base + 3);
            }
            let index_bytes = bytemuck_cast_slice(&indices);
            gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, index_bytes, glow::STATIC_DRAW);

            // Set vertex attributes
            let stride = (VERTEX_FLOATS * 4) as i32;

            // a_pos: location=0, vec2
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);

            // a_uv: location=1, vec2
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, stride, 8);

            gl.bind_vertex_array(None);

            let max_texture_size = gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE).max(0) as u32;
            info!("ImageRenderer initialized (max texture {max_texture_size})");

            Ok(Self {
                shader,
                vao,
                vbo,
                ebo,
                textures: HashMap::new(),
                texture_bytes: 0,
                retired: None,
                generation: 0,
                draw_queue: Vec::new(),
                rotation: 0,
                max_texture_size,
            })
        }
    }

    pub fn set_rotation(&mut self, rotation: u32) {
        self.rotation = rotation;
    }

    /// Upload image texture with explicit key.
    /// Use `image_key(pane_id, image_id)` to generate the key.
    fn upload_image(&mut self, gl: &glow::Context, key: u64, image: &TerminalImage) {
        let bytes = image.current_frame_data().len();
        if bytes > MAX_TEXTURE_BYTES {
            return;
        }
        if image.width.max(image.height) > self.max_texture_size {
            log::debug!("Image {}x{} exceeds the GPU texture limit {}, not drawn",
                image.width, image.height, self.max_texture_size);
            return;
        }
        while self.textures.len() >= MAX_CACHED_TEXTURES
            || self.texture_bytes + bytes > MAX_TEXTURE_BYTES
        {
            let Some((&oldest, _)) = self
                .textures
                .iter()
                .min_by_key(|(_, entry)| entry.generation)
            else {
                break;
            };
            if let Some(entry) = self.textures.remove(&oldest) {
                self.texture_bytes -= entry.bytes;
                unsafe {
                    gl.delete_texture(entry.texture);
                }
            }
        }

        if let Some(mut entry) = self.retired.take() {
            if entry.size == (image.width, image.height) && entry.bytes == bytes {
                // flush uploads all pixels before the first draw of this key.
                // No old image ID or placement survives the transfer.
                entry.dirty = true;
                self.texture_bytes += bytes;
                self.textures.insert(key, entry);
                return;
            }
            unsafe { gl.delete_texture(entry.texture); }
        }
        unsafe {
            let texture = match gl.create_texture() {
                Ok(t) => t,
                Err(e) => {
                    log::warn!("Failed to create texture: {}", e);
                    return;
                }
            };

            gl.bind_texture(glow::TEXTURE_2D, Some(texture));

            // Upload as RGBA texture
            crate::latency::video(crate::latency::VideoStage::Upload, || gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                image.width as i32,
                image.height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                Some(image.current_frame_data()),
            ));

            // Texture parameters
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );

            gl.bind_texture(glow::TEXTURE_2D, None);

            self.texture_bytes += bytes;
            self.textures.insert(
                key,
                CachedTexture {
                    size: (image.width, image.height),
                    dirty: false,
                    texture,
                    generation: self.generation,
                    bytes,
                },
            );
            info!(
                "Image texture uploaded: key=0x{:x} {}x{} (cache: {}/{})",
                key,
                image.width,
                image.height,
                self.textures.len(),
                MAX_CACHED_TEXTURES
            );
        }
    }

    /// Stage a replacement while the previous page flip is pending. Only
    /// recycle a removed image in this pane with identical texture storage.
    pub fn stage_replacement(&mut self, gl: &glow::Context, pane: u32, term: &mut crate::terminal::Terminal) {
        let [placement] = term.grid.image_placements.as_slice() else { return };
        let id = placement.id;
        let key = image_key(pane, id);
        if placement.is_virtual || !term.dirty_image_ids.contains(&id) || self.textures.contains_key(&key) {
            return;
        }
        let Some(image) = term.images.get(id) else { return };
        let bytes = image.current_frame_data().len();
        if bytes < 1024 * 1024 { return; }
        // PTY processing prunes removed IDs from dirty_image_ids. The GPU
        // cache still owns the old texture until the next sync_textures.
        let Some((&previous, _)) = self.textures.iter().find(|&(&old, t)| {
            (old >> 32) as u32 == pane
                && t.bytes == bytes
                && t.size == (image.width, image.height)
                && !term.images.contains(old as u32)
        }) else { return };
        let mut entry = self.textures.remove(&previous).unwrap();
        entry.dirty = true;
        crate::latency::video(crate::latency::VideoStage::Preupload, || entry.bind(gl, image));
        unsafe { gl.bind_texture(glow::TEXTURE_2D, None); }
        self.textures.insert(key, entry);
        term.dirty_image_ids.remove(&id);
    }

    /// Clear draw queue
    pub fn begin(&mut self) {
        self.draw_queue.clear();
    }

    /// Add image to draw queue with UV coordinates (texture sub-region)
    pub fn draw_uv(&mut self, key: u64, x: f32, y: f32, w: f32, h: f32, u0: f32, v0: f32, u1: f32, v1: f32) {
        self.draw_queue.push(DrawCall { key, x, y, w, h, u0, v0, u1, v1 });
    }

    /// Flush draw queue
    pub fn flush(
        &mut self,
        gl: &glow::Context,
        screen_width: u32,
        screen_height: u32,
        images: &crate::terminal::ImageRegistry,
    ) {
        if self.draw_queue.is_empty() {
            return;
        }

        unsafe {
            // Enable blending
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);

            // Bind shader
            self.shader.bind(gl);

            // Set orthographic projection matrix (rotation-aware)
            let projection = super::shader::ortho_projection_rotated(
                screen_width as f32,
                screen_height as f32,
                self.rotation,
            );
            self.shader.set_projection(gl, &projection);
            self.shader.set_image_unit(gl, 0);

            // Bind VAO
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));

            // Batch adjacent placements of one texture without changing blend order.
            gl.active_texture(glow::TEXTURE0);
            let mut vertices = [0.0_f32; MAX_IMAGES * 16];
            let mut index = 0;
            while index < self.draw_queue.len() {
                let key = self.draw_queue[index].key;
                let count = self.draw_queue[index..].iter().take(MAX_IMAGES)
                    .take_while(|call| call.key == key).count();
                let batch = index..index + count;
                index += count;
                let Some(image) = images.get(key as u32) else { continue };
                if self.textures.get(&key).is_some_and(|entry| entry.size != (image.width, image.height)) {
                    let entry = self.textures.remove(&key).unwrap();
                    self.texture_bytes -= entry.bytes;
                    gl.delete_texture(entry.texture);
                }
                if !self.textures.contains_key(&key) { self.upload_image(gl, key, image); }
                let Some(entry) = self.textures.get_mut(&key) else { continue };
                self.generation = self.generation.wrapping_add(1);
                entry.generation = self.generation;
                entry.bind(gl, image);
                for (call, quad) in self.draw_queue[batch].iter().zip(vertices.chunks_exact_mut(16)) {
                    let DrawCall { x, y, w, h, u0, v0, u1, v1, .. } = *call;
                    quad.copy_from_slice(&[x, y, u0, v0, x+w, y, u1, v0,
                                           x+w, y+h, u1, v1, x, y+h, u0, v1]);
                }
                // Fresh storage each upload: the previous draw may still read the old one.
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytemuck_cast_slice(&vertices[..count*16]), glow::STREAM_DRAW);
                gl.draw_elements(glow::TRIANGLES, (count*6) as i32, glow::UNSIGNED_SHORT, 0);
            }

            gl.bind_vertex_array(None);
            gl.disable(glow::BLEND);
        }
    }

    /// Keep dirtiness until the image is next visible, even across hidden tabs.
    pub fn sync_textures(&mut self, gl: &glow::Context, state: impl Fn(u32, u32) -> Option<bool>) {
        debug_assert_eq!(
            self.texture_bytes,
            self.textures.values().map(|entry| entry.bytes).sum::<usize>()
        );
        self.discard_retired(gl);
        self.textures.retain(|&key, entry| {
            if let Some(changed) = state((key >> 32) as u32, key as u32) {
                entry.dirty |= changed;
                true
            } else {
                self.texture_bytes -= entry.bytes;
                if self.retired.is_none() {
                    self.retired = Some(*entry);
                } else {
                    unsafe { gl.delete_texture(entry.texture); }
                }
                false
            }
        });
    }

    pub fn discard_retired(&mut self, gl: &glow::Context) {
        if let Some(entry) = self.retired.take() {
            unsafe { gl.delete_texture(entry.texture); }
        }
    }

    /// Clear all cached textures (call after GPU state loss, e.g., suspend/resume)
    /// Images will be re-uploaded from terminal's image cache on next render
    pub fn invalidate_all(&mut self, gl: &glow::Context) {
        self.discard_retired(gl);
        unsafe {
            for entry in self.textures.values() {
                gl.delete_texture(entry.texture);
            }
        }
        self.textures.clear();
        self.texture_bytes = 0;
        log::info!("ImageRenderer: all textures invalidated");
    }

    /// Release resources
    pub fn destroy(&mut self, gl: &glow::Context) {
        self.discard_retired(gl);
        unsafe {
            for entry in self.textures.values() {
                gl.delete_texture(entry.texture);
            }
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.vbo);
            gl.delete_buffer(self.ebo);
        }
        self.shader.destroy(gl);
    }
}

/// Compile shader and link program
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
            .map_err(|e| anyhow!("Failed to create program (image): {}", e))?;

        gl.attach_shader(program, vs);
        gl.attach_shader(program, fs);
        gl.link_program(program);

        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            gl.delete_shader(vs);
            gl.delete_shader(fs);
            return Err(anyhow!("Shader link failed (image): {}", log));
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
            .map_err(|e| anyhow!("Failed to create shader (image): {}", e))?;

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
                "{} shader compile failed (image): {}",
                type_name,
                log
            ));
        }

        Ok(shader)
    }
}

use super::bytemuck_cast_slice;
