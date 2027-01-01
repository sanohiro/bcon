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
precision highp float;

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
precision highp float;

in vec2 v_uv;

uniform sampler2D u_image;
uniform vec4 u_bounds;

out vec4 frag_color;

vec4 premultiply(vec4 pixel) {
    return vec4(pixel.rgb * pixel.a, pixel.a);
}

// Keep the upload in straight RGBA for frame patches. Only mixed coverage
// needs manual filtering: hardware linear filtering otherwise mixes RGB
// from fully transparent neighbors before the alpha weight is applied.
vec4 weighted_sample(vec2 uv) {
    uv = clamp(uv, u_bounds.xy, u_bounds.zw);
    vec4 pixel = textureLod(u_image, uv, 0.0);
    if (pixel.a == 1.0) return pixel;
    if (pixel.a == 0.0) return vec4(0.0);

    ivec2 tex_size = textureSize(u_image, 0);
    vec2 size = vec2(tex_size);
    vec2 pos = clamp(uv * size - 0.5, floor(u_bounds.xy * size), floor(u_bounds.zw * size));
    ivec2 lo = clamp(ivec2(floor(pos)), ivec2(0), tex_size - 1);
    ivec2 hi = clamp(ivec2(ceil(pos)), ivec2(0), tex_size - 1);
    vec2 f = fract(pos);
    vec4 top = mix(premultiply(texelFetch(u_image, lo, 0)),
                   premultiply(texelFetch(u_image, ivec2(hi.x, lo.y), 0)), f.x);
    vec4 bottom = mix(premultiply(texelFetch(u_image, ivec2(lo.x, hi.y), 0)),
                      premultiply(texelFetch(u_image, hi, 0)), f.x);
    return mix(top, bottom, f.y);
}

vec4 filtered_image() {
    // The UV footprint also handles rotated, clipped and tiled placements.
    vec2 size = vec2(textureSize(u_image, 0));
    vec2 span = fwidth(v_uv) * size;
    if (max(span.x, span.y) <= 2.001) return weighted_sample(v_uv);

    // Each linear tap covers two texels. Size each axis separately so a
    // narrow strip stays sharp. Ignore rounding noise at exact ratios.
    // Down to 1/16 every texel counts. Smaller previews spread the taps,
    // so an image never costs more than it does at 1/8.
    ivec2 taps = ivec2(clamp(ceil((span - 0.001) * 0.5), 1.0, 8.0));
    vec2 extent = max(span - 2.0, 0.0) / size;
    vec2 stride = extent / max(vec2(taps) - 1.0, vec2(1.0));
    vec2 start = v_uv - extent * 0.5;
    vec4 sum = vec4(0.0);
    for (int y = 0; y < taps.y; ++y) {
        for (int x = 0; x < taps.x; ++x) {
            sum += weighted_sample(start + vec2(x, y) * stride);
        }
    }
    return sum / float(taps.x * taps.y);
}

void main() {
    vec4 pixel = filtered_image();
    // Preserve the existing straight-alpha blend state.
    frag_color = pixel.a > 0.0 ? vec4(pixel.rgb / pixel.a, pixel.a) : vec4(0.0);
}
"#;

use super::INDICES_PER_QUAD;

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
    uploaded: Option<(u64, u32)>,
    texture: glow::Texture,
    generation: u64,
    bytes: usize,
}

fn valid_rgba(width: u32, height: u32, bytes: usize) -> bool {
    width > 0 && height > 0 && (width as usize).checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4)) == Some(bytes)
}

#[test]
fn texture_storage_matches_the_upload() {
    assert!(valid_rgba(2, 3, 24));
    assert!(!valid_rgba(2, 3, 23));
    assert!(!valid_rgba(0, 3, 0));
    assert!(!valid_rgba(u32::MAX, u32::MAX, 4));
}

impl CachedTexture {
    fn bind(&mut self, gl: &glow::Context, image: &TerminalImage) {
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            if self.dirty {
                crate::latency::video(crate::latency::VideoStage::Upload, || {
                    // ES 2 has no core row-length unpack state.
                    let strided = gl.version().major >= 3;
                    let (first, second) = image.upload_patches(self.uploaded, strided)
                        .filter(|&(rect, second)| {
                            (strided || (rect[2] == image.width && second.is_none()))
                                && std::iter::once(rect).chain(second).all(|[x, y, w, h]| {
                                    w > 0 && h > 0 && w <= image.width && h <= image.height
                                        && x <= image.width - w && y <= image.height - h
                                })
                        })
                        .unwrap_or(([0, 0, image.width, image.height], None));
                    let set_stride = first[2] != image.width || second.is_some();
                    if set_stride {
                        gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, image.width as i32);
                    }
                    let pixels = image.current_frame_data();
                    for [x, y, w, h] in std::iter::once(first).chain(second) {
                        let offset = (y as usize * image.width as usize + x as usize) * 4;
                        gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, x as i32, y as i32, w as i32,
                            h as i32, glow::RGBA, glow::UNSIGNED_BYTE,
                            glow::PixelUnpackData::Slice(&pixels[offset..]));
                    }
                    if set_stride {
                        gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
                    }
                });
                self.uploaded = Some(image.scanout_key());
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
    u_bounds: glow::UniformLocation,
}

impl ImageShader {
    fn new(gl: &glow::Context) -> Result<Self> {
        let program = super::shader::compile_program(gl, ["image_vs", "image_fs", "image_link"], IMAGE_VERTEX_SHADER, IMAGE_FRAGMENT_SHADER)?;
        let cleanup = super::program_cleanup(gl, program);

        let u_projection = unsafe {
            gl.get_uniform_location(program, "u_projection")
                .ok_or_else(|| anyhow!("u_projection uniform not found (image)"))?
        };
        let u_image = unsafe {
            gl.get_uniform_location(program, "u_image")
                .ok_or_else(|| anyhow!("u_image uniform not found"))?
        };

        let u_bounds = unsafe {
            gl.get_uniform_location(program, "u_bounds")
                .ok_or_else(|| anyhow!("u_bounds uniform not found"))?
        };
        cleanup.disarm();
        Ok(Self {
            program,
            u_projection,
            u_image,
            u_bounds,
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
    source: Option<(u32, u32, u32, u32)>,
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
    #[cfg(test)]
    pub(crate) allocations: usize,
    shader: ImageShader,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    ebo: glow::Buffer,
    /// Texture cache (key -> (texture, last_access_generation))
    textures: HashMap<u64, CachedTexture>,
    /// Bytes in active and retired textures combined.
    texture_bytes: usize,
    /// Removed IDs are reusable only during this render, within both cache limits.
    retired: Vec<CachedTexture>,
    /// Monotonic generation counter for LRU tracking
    generation: u64,
    frame_start: u64,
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
        let (vao, vbo, ebo) = super::indexed_buffers(gl).inspect_err(|_| shader.destroy(gl))?;

        unsafe {
            // VAO
            gl.bind_vertex_array(Some(vao));

            // VBO
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));

            // EBO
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
                #[cfg(test)]
                allocations: 0,
                shader,
                vao,
                vbo,
                ebo,
                textures: HashMap::new(),
                texture_bytes: 0,
                retired: Vec::new(),
                generation: 0,
                frame_start: 0,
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
        if let Some(slot) = self.retired.iter().position(|entry|
            entry.size == (image.width, image.height) && entry.bytes == bytes)
        {
            // The next bind must replace every pixel, even across panes and
            // when the new frame has a sparse update with a matching serial.
            let mut entry = self.retired.swap_remove(slot);
            entry.uploaded = None;
            entry.dirty = true;
            self.textures.insert(key, entry);
            return;
        }
        while self.textures.len() + self.retired.len() >= MAX_CACHED_TEXTURES
            || self.texture_bytes + bytes > MAX_TEXTURE_BYTES
        {
            if let Some(entry) = self.retired.pop() {
                self.texture_bytes -= entry.bytes;
                unsafe { gl.delete_texture(entry.texture); }
                continue;
            }
            let Some((&oldest, _)) = self
                .textures
                .iter()
                // Once all remaining textures have been drawn this frame,
                // recycle the most recent slot for overflow. Evicting the
                // oldest would force a full re-upload on every ordered pass.
                .min_by_key(|(_, entry)| if entry.generation > self.frame_start {
                    (true, u64::MAX - entry.generation)
                } else {
                    (false, entry.generation)
                })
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

        unsafe {
            let texture = match gl.create_texture() {
                Ok(t) => t,
                Err(e) => {
                    log::warn!("Failed to create texture: {}", e);
                    return;
                }
            };

            gl.bind_texture(glow::TEXTURE_2D, Some(texture));

            #[cfg(test)]
            { self.allocations += 1; }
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
                    uploaded: Some(image.scanout_key()),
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
        if term.dirty_image_ids.is_empty() { return; }
        let Some(placement) = term.single_visible_placement() else { return };
        let id = placement.id;
        let key = image_key(pane, id);
        if placement.is_virtual
            || !term.dirty_image_ids.contains(&id) || self.textures.contains_key(&key) {
            return;
        }
        let Some(image) = term.images.get(id) else { return };
        let bytes = image.current_frame_data().len();
        if bytes < 1024 * 1024 || !valid_rgba(image.width, image.height, bytes) { return; }
        // PTY processing prunes removed IDs from dirty_image_ids. The GPU
        // cache still owns the old texture until the next sync_textures.
        let Some((&previous, _)) = self.textures.iter().find(|&(&old, t)| {
            (old >> 32) as u32 == pane
                && t.bytes == bytes
                && t.size == (image.width, image.height)
                && !term.images.contains(old as u32)
        }) else { return };
        let mut entry = self.textures.remove(&previous).unwrap();
        entry.uploaded = None;
        entry.dirty = true;
        self.generation = self.generation.wrapping_add(1);
        entry.generation = self.generation;
        crate::latency::video(crate::latency::VideoStage::Preupload, || entry.bind(gl, image));
        unsafe { gl.bind_texture(glow::TEXTURE_2D, None); }
        self.textures.insert(key, entry);
        term.dirty_image_ids.remove(&id);
    }

    /// Clear draw queue
    pub fn begin(&mut self) {
        self.draw_queue.clear();
    }

    /// Clamp filtering to the original source, not to a scrolled fragment
    /// or an individual Unicode placeholder tile within the image.
    pub fn draw_uv(&mut self, key: u64, [x, y, w, h]: [f32; 4], (u0, v0, u1, v1): (f32, f32, f32, f32),
                   source: Option<(u32, u32, u32, u32)>) {
        self.draw_queue.push(DrawCall { key, source, x, y, w, h, u0, v0, u1, v1 });
    }

    /// Cull before texture allocation/upload. Round outwards like scissor_logical
    /// and leave the UVs of partially visible quads to the rasterizer.
    pub fn retain_visible(&mut self, (x, y, w, h): (f32, f32, f32, f32)) -> bool {
        let (left, top, right, bottom) = (x.floor(), y.floor(), (x+w).ceil(), (y+h).ceil());
        self.draw_queue.retain(|q| q.w > 0.0 && q.h > 0.0
            && q.x < right && q.y < bottom && q.x + q.w > left && q.y + q.h > top);
        !self.draw_queue.is_empty()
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
            // Keep the alpha of transparent KMS foregrounds premultiplied.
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
            self.shader.set_image_unit(gl, 0);

            // Bind VAO
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));

            // Batch adjacent placements of one texture without changing blend order.
            gl.active_texture(glow::TEXTURE0);
            let mut vertices = [0.0_f32; MAX_IMAGES * 16];
            let mut index = 0;
            while index < self.draw_queue.len() {
                let DrawCall { key, source, .. } = self.draw_queue[index];
                let count = self.draw_queue[index..].iter().take(MAX_IMAGES)
                    .take_while(|call| call.key == key && call.source == source).count();
                let batch = index..index + count;
                index += count;
                let Some(image) = images.get(key as u32) else { continue };
                if !valid_rgba(image.width, image.height, image.current_frame_data().len()) { continue; }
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
                // CLAMP_TO_EDGE applies to the entire texture. For a crop the
                // first and last texel centers are the safe bilinear limits.
                let (x, y, w, h) = source.unwrap_or((0, 0, image.width, image.height));
                let x0 = x.min(image.width - 1);
                let y0 = y.min(image.height - 1);
                let x1 = x.saturating_add(w).clamp(x0 + 1, image.width);
                let y1 = y.saturating_add(h).clamp(y0 + 1, image.height);
                let (pw, ph) = (image.width as f32, image.height as f32);
                gl.uniform_4_f32(Some(&self.shader.u_bounds),
                    (x0 as f32 + 0.5) / pw, (y0 as f32 + 0.5) / ph,
                    (x1 as f32 - 0.5) / pw, (y1 as f32 - 0.5) / ph);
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
            self.textures.values().chain(&self.retired).map(|entry| entry.bytes).sum::<usize>()
        );
        self.frame_start = self.generation;
        self.discard_retired(gl);
        self.textures.retain(|&key, entry| {
            if let Some(changed) = state((key >> 32) as u32, key as u32) {
                entry.dirty |= changed;
                true
            } else {
                self.retired.push(*entry);
                false
            }
        });
    }

    pub fn discard_retired(&mut self, gl: &glow::Context) {
        for entry in self.retired.drain(..) {
            self.texture_bytes -= entry.bytes;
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

use super::bytemuck_cast_slice;
