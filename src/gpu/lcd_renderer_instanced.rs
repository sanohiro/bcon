//! LCD subpixel rendering text renderer (Instanced version)
//!
//! High-quality text rendering with FreeType + RGB atlas + LCD shader
//! Uses GPU instancing: 1 instance = 1 glyph

use anyhow::{anyhow, Result};
use glow::HasContext;
use log::info;
use std::cell::Cell;

use crate::constants::{LCD_DEFAULT_CONTRAST, LCD_DEFAULT_GAMMA};
use crate::font::lcd_atlas::{GlyphInfo, LcdGlyphAtlas};
use crate::gpu::shader;

/// Instanced LCD vertex shader
/// gl_VertexID determines corner (0-3), instance data provides position/UV/colors
const LCD_VERTEX_SHADER: &str = r#"#version 300 es
precision highp float;

// Per-instance attributes
layout(location = 0) in vec4 a_pos_size;     // xy = position, zw = size
layout(location = 1) in vec4 a_uv_pos_size;  // xy = uv position, zw = uv size
layout(location = 2) in vec4 a_fg_color;
layout(location = 3) in vec3 a_bg_color;
layout(location = 4) in float a_lcd_disable; // LCD mix or grayscale tone selector

uniform mat4 u_projection;
uniform sampler2D u_atlas;

out vec2 v_uv;
flat out vec4 v_fg_linear;
flat out vec3 v_bg_linear;
flat out float v_lcd_disable;
#ifdef GRAYSCALE
flat out vec4 v_ink;
#endif

float srgb_to_linear_channel(float c) {
    return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4);
}
vec3 srgb_to_linear(vec3 srgb) {
    return vec3(
        srgb_to_linear_channel(srgb.r),
        srgb_to_linear_channel(srgb.g),
        srgb_to_linear_channel(srgb.b)
    );
}

void main() {
    // gl_VertexID: 0=TL, 1=TR, 2=BL, 3=BR (triangle strip order)
    vec2 corner = vec2(
        float(gl_VertexID & 1),        // x: 0,1,0,1
        float((gl_VertexID >> 1) & 1)  // y: 0,0,1,1
    );

    vec2 pos = a_pos_size.xy + corner * a_pos_size.zw;
    vec2 uv = a_uv_pos_size.xy + corner * a_uv_pos_size.zw;

    gl_Position = u_projection * vec4(pos, 0.0, 1.0);
    // Convert half texels against the current physical texture dimensions.
    vec2 atlas = vec2(textureSize(u_atlas, 0));
    v_uv = uv * (0.5 / atlas);
    v_fg_linear = vec4(srgb_to_linear(a_fg_color.rgb), a_fg_color.a);
    v_bg_linear = srgb_to_linear(a_bg_color);
    v_lcd_disable = a_lcd_disable;
#ifdef GRAYSCALE
    // On light backgrounds linear blending can desaturate colored edges.
    // Redistribute the contrast correction between channels. Subtracting
    // dot(w,d*d)/dot(w,d) makes the change in linear luminance zero.
    const vec3 w = vec3(0.2126, 0.7152, 0.0722);
    vec3 d = v_bg_linear - v_fg_linear.rgb;
    float ink = clamp(dot(w, d), 0.0, 1.0);
    v_ink = vec4(ink);
    float chroma = max(max(v_fg_linear.r, v_fg_linear.g), v_fg_linear.b)
                 - min(min(v_fg_linear.r, v_fg_linear.g), v_fg_linear.b);
    float paper = min(min(v_bg_linear.r, v_bg_linear.g), v_bg_linear.b);
    if (ink > 0.5 && paper > 0.6 && chroma > 0.02) {
        // mean >= ink, so no channel can exceed one. Bound the
        // reduction even if one ink component is lighter than the paper.
        float t = smoothstep(0.02, 0.22, chroma) * smoothstep(0.6, 0.95, paper)
                * smoothstep(0.5, 0.8, ink);
        float mean = dot(w, d * d) / ink;
        float floor_delta = min(0.0, min(d.r, min(d.g, d.b)));
        v_ink.rgb += min(t, ink / (mean - floor_delta)) * (d - vec3(mean));
    }
#endif
}
"#;

const LCD_FRAGMENT_SHADER: &str = r#"#version 300 es
precision highp float;

in vec2 v_uv;
flat in vec4 v_fg_linear;
flat in vec3 v_bg_linear;
flat in float v_lcd_disable;
#ifdef GRAYSCALE
flat in vec4 v_ink;
#endif

uniform sampler2D u_atlas;
uniform float u_gamma;
uniform float u_stem_darkening;
uniform float u_contrast;
uniform float u_fringe_reduction;
uniform int u_subpixel_bgr;
uniform bool u_over_video;

out vec4 frag_color;

float linear_to_srgb_channel(float c) {
    return c <= 0.0031308 ? c * 12.92 : 1.055 * pow(c, 1.0/2.4) - 0.055;
}
vec3 linear_to_srgb(vec3 linear) {
    return vec3(
        linear_to_srgb_channel(max(linear.r, 0.0)),
        linear_to_srgb_channel(max(linear.g, 0.0)),
        linear_to_srgb_channel(max(linear.b, 0.0))
    );
}

void main() {
    // A translucent rectangle is composited against the framebuffer.
    if (v_lcd_disable < 0.0) {
        frag_color = vec4(linear_to_srgb(v_fg_linear.rgb), v_fg_linear.a);
        return;
    }
    // Geometric masks store linear area coverage even in the LCD atlas.
    // Blend exactly as a solid texel with its alpha scaled by coverage.
    vec3 mask = texture(u_atlas, v_uv).rgb;
    if (v_lcd_disable == 3.0) {
        if (mask.r == 0.0) discard;
        float a = mask.r * v_fg_linear.a;
        vec3 c = mix(v_bg_linear, v_fg_linear.rgb, a);
        frag_color = vec4(linear_to_srgb(c), u_over_video ? 1.0 : a);
        return;
    }
#ifdef GRAYSCALE
    // R8 has one coverage value. No channel reordering or fringe mixing.
    float gray = mask.r;
    if (gray == 0.0) discard;
    gray = pow(gray, u_gamma);
    if (u_contrast != 1.0 && gray < 1.0) {
        gray = clamp((gray - 0.5) * u_contrast + 0.5, 0.0, 1.0);
    }
    if (u_stem_darkening > 0.0) {
        gray = min(gray + smoothstep(0.0, 0.5, gray) * u_stem_darkening, 1.0);
    }
    if (gray == 0.0) discard;
    vec3 coverage = vec3(gray);
#else
    vec3 coverage = mask;
    if (all(equal(coverage, vec3(0.0)))) discard;

    if (u_subpixel_bgr == 1) {
        coverage = coverage.bgr;
    }

    if (u_fringe_reduction > 0.0) {
        float avg = (coverage.r + coverage.g + coverage.b) / 3.0;
        coverage = mix(coverage, vec3(avg), u_fringe_reduction);
    }

    coverage = pow(coverage, vec3(u_gamma));

    if (u_contrast != 1.0 && any(lessThan(coverage, vec3(1.0)))) {
        coverage = clamp((coverage - 0.5) * u_contrast + 0.5, 0.0, 1.0);
    }

    if (u_stem_darkening > 0.0) {
        float avg_cov = (coverage.r + coverage.g + coverage.b) / 3.0;
        float darken = smoothstep(0.0, 0.5, avg_cov) * u_stem_darkening;
        coverage = min(coverage + darken, vec3(1.0));
    }

    // Empty LCD padding can overlap a neighboring stroke.
    float peak = max(max(coverage.r, coverage.g), coverage.b);
    if (peak == 0.0) discard;
#endif

#ifndef GRAYSCALE
    // On light backgrounds, peak coverage widens verticals without
    // helping thin horizontal strokes. Use the mean for dark ink and
    // keep peak suppression for light text on dark or colored cells.
    float dark_ink = clamp(dot(v_bg_linear - v_fg_linear.rgb,
                               vec3(0.2126, 0.7152, 0.0722)), 0.0, 1.0);
    float gray = mix(peak, dot(coverage, vec3(1.0 / 3.0)), dark_ink);
    coverage = mix(coverage, vec3(gray), v_lcd_disable);
#endif

    // Compensate for the loss of apparent weight in linear-light blending.
    // Favor weak samples split across rows. The curve is monotone, fixes
    // zero and one, and does not depend on the zoom level.
#ifdef GRAYSCALE
    // Match the edge contrast of light ink on the default dark console.
    // Toward pure black, keep the same fraction of the sRGB contrast
    // range. Fade the correction out by linear RGB 0.025 (sRGB 44/255).
    float k = 2.4 - 1.65 * gray;
    if (v_lcd_disable == 2.0) {
        float brightest = max(v_fg_linear.r, max(v_fg_linear.g, v_fg_linear.b));
        float black = max(0.0, 1.0 - 40.0 * brightest);
        black *= black;
        k = (6.25 + 1.25 * black) / (1.0 + 7.5 * gray) + (0.1875 - 0.0875 * black);
    }
    vec4 adjusted = vec4(gray) + v_ink * gray * (1.0 - gray) * k;
    coverage = adjusted.rgb;
    float alpha = adjusted.a * v_fg_linear.a;
#else
    coverage += dark_ink * coverage * (1.0 - coverage) * (2.4 - 1.65 * coverage);
    float alpha = max(max(coverage.r, coverage.g), coverage.b) * v_fg_linear.a;
#endif

    vec3 blended_linear = mix(v_bg_linear, v_fg_linear.rgb, coverage * v_fg_linear.a);
    vec3 blended_srgb = linear_to_srgb(blended_linear);

    // With blending off the RGB already includes the entire background.
    frag_color = vec4(blended_srgb, u_over_video ? 1.0 : alpha);
}
"#;

/// LCD shader for instanced rendering
pub struct LcdShaderInstanced {
    program: glow::Program,
    pub u_projection: glow::UniformLocation,
    pub u_atlas: glow::UniformLocation,
    pub u_gamma: glow::UniformLocation,
    pub u_stem_darkening: glow::UniformLocation,
    pub u_contrast: glow::UniformLocation,
    u_fringe_reduction: Option<glow::UniformLocation>,
    u_over_video: glow::UniformLocation,
    u_subpixel_bgr: Option<glow::UniformLocation>,
}

impl LcdShaderInstanced {
    pub fn new(gl: &glow::Context, mode: crate::font::freetype::LcdMode) -> Result<Self> {
        let (vs, fs);
        let (vertex, fragment) = if mode == crate::font::freetype::LcdMode::Grayscale {
            let gray = |shader: &str| shader.replacen("\n", "\n#define GRAYSCALE\n", 1);
            vs = gray(LCD_VERTEX_SHADER);
            fs = gray(LCD_FRAGMENT_SHADER);
            (vs.as_str(), fs.as_str())
        } else {
            (LCD_VERTEX_SHADER, LCD_FRAGMENT_SHADER)
        };
        let program = super::shader::compile_program(gl, ["lcd_vs", "lcd_fs", "lcd_link"], vertex, fragment)?;
        let cleanup = super::program_cleanup(gl, program);

        let u_projection = unsafe {
            gl.get_uniform_location(program, "u_projection")
                .ok_or_else(|| anyhow!("u_projection uniform not found"))?
        };
        let u_atlas = unsafe {
            gl.get_uniform_location(program, "u_atlas")
                .ok_or_else(|| anyhow!("u_atlas uniform not found"))?
        };
        let u_gamma = unsafe {
            gl.get_uniform_location(program, "u_gamma")
                .ok_or_else(|| anyhow!("u_gamma uniform not found"))?
        };
        let u_stem_darkening = unsafe {
            gl.get_uniform_location(program, "u_stem_darkening")
                .ok_or_else(|| anyhow!("u_stem_darkening uniform not found"))?
        };
        let u_contrast = unsafe {
            gl.get_uniform_location(program, "u_contrast")
                .ok_or_else(|| anyhow!("u_contrast uniform not found"))?
        };
        let u_fringe_reduction = unsafe {
            gl.get_uniform_location(program, "u_fringe_reduction")
        };
        let u_subpixel_bgr = unsafe {
            gl.get_uniform_location(program, "u_subpixel_bgr")
        };

        let u_over_video = unsafe { gl.get_uniform_location(program, "u_over_video") }
            .ok_or_else(|| anyhow!("u_over_video uniform not found"))?;
        info!("LCD instanced shader compiled");
        cleanup.disarm();
        Ok(Self {
            program,
            u_projection,
            u_atlas,
            u_gamma,
            u_stem_darkening,
            u_contrast,
            u_fringe_reduction,
            u_over_video,
            u_subpixel_bgr,
        })
    }

    pub fn bind(&self, gl: &glow::Context) {
        unsafe {
            gl.use_program(Some(self.program));
        }
    }

    pub fn set_projection(&self, gl: &glow::Context, matrix: &[f32; 16]) {
        unsafe {
            gl.uniform_matrix_4_f32_slice(Some(&self.u_projection), false, matrix);
        }
    }

    pub fn set_atlas_unit(&self, gl: &glow::Context, unit: i32) {
        unsafe {
            gl.uniform_1_i32(Some(&self.u_atlas), unit);
        }
    }

    pub fn set_gamma(&self, gl: &glow::Context, gamma: f32) {
        unsafe {
            gl.uniform_1_f32(Some(&self.u_gamma), gamma);
        }
    }

    pub fn set_stem_darkening(&self, gl: &glow::Context, strength: f32) {
        unsafe {
            gl.uniform_1_f32(Some(&self.u_stem_darkening), strength);
        }
    }

    fn set_contrast(&self, gl: &glow::Context, contrast: f32) {
        unsafe {
            gl.uniform_1_f32(Some(&self.u_contrast), contrast);
        }
    }

    pub fn set_fringe_reduction(&self, gl: &glow::Context, reduction: f32) {
        unsafe {
            gl.uniform_1_f32(self.u_fringe_reduction.as_ref(), reduction);
        }
    }

    pub fn set_subpixel_bgr(&self, gl: &glow::Context, bgr: bool) {
        unsafe {
            gl.uniform_1_i32(self.u_subpixel_bgr.as_ref(), if bgr { 1 } else { 0 });
        }
    }

    pub fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_program(self.program);
        }
    }
}

use super::MAX_TEXT_QUADS;

// R8 has no LCD channels to mix. Reserve 2.0 for its contrast curve,
// outside the LCD mix range and the negative rectangle sentinel.
const CURVE_TONE: f32 = 2.0;
const CELL_MASK: f32 = 3.0;

/// `x.round()` for a position on the screen. Plain x86-64 has no such
/// instruction and would call libm twice for every glyph.
#[inline(always)]
pub(crate) fn round_px(x: f32) -> f32 {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{_mm_cvttss_si32, _mm_set_ss};
        // The float immediately below 0.5 keeps the last value below a
        // tie from rounding up during addition. At the tie itself the sum
        // rounds to the next integer. Apply the same bias to the magnitude
        // of negative positions, then truncate toward zero.
        let biased = x + 0.5f32.next_down().copysign(x);
        // SAFETY: SSE2 is part of x86-64. Screen coordinates fit in i32.
        unsafe { _mm_cvttss_si32(_mm_set_ss(biased)) as f32 }
    }
    #[cfg(not(target_arch = "x86_64"))]
    x.round()
}

/// Center of the reserved solid texel
const SOLID: [u16; 4] = [1, 1, 0, 0];

// Logical atlas positions are integer texels or a half-texel sample
// for solid rectangles. Keep geometry and colors at full precision.
#[repr(C)]
#[derive(Clone, Copy)]
struct Instance {
    rect: [f32; 4],
    atlas: [u16; 4],
    fg: [f32; 4],
    bg: [f32; 3],
    lcd_disable: f32,
}
const _: () = assert!(std::mem::size_of::<Instance>() == 56);

// SAFETY: repr(C) and the size check above account for all 56 bytes of numeric fields.
unsafe impl super::GpuBytes for Instance {}

type InstanceBuffer = (glow::VertexArray, glow::Buffer);

// Uniforms belong to the linked program, including across context handoff.
// The transient video flag is set and restored independently.
#[derive(Clone, Copy, PartialEq)]
struct TextUniforms {
    viewport: (u32, u32, u32),
    tone: [f32; 4],
    bgr: bool,
}

/// LCD text renderer using GPU instancing
pub struct LcdTextRendererInstanced {
    shader: LcdShaderInstanced,
    uniforms: Cell<Option<TextUniforms>>,
    buffers: Vec<InstanceBuffer>,
    next_buffer: Cell<usize>,
    instances: Vec<Instance>,
    box_lines: crate::drawing::box_lines::Cache,
    has_translucent_rect: bool,
    background_pixels: Vec<[u8; 4]>,
    background_copy: Option<(glow::Texture, glow::Framebuffer)>,
    copy_disabled: bool,
    default_bg: [f32; 3],
    subpixel_bgr: bool,
    gamma: f32,
    stem_darkening: f32,
    contrast: f32,
    fringe_reduction: f32,
    rotation: u32,
}

impl LcdTextRendererInstanced {
    pub fn new(gl: &glow::Context, mode: crate::font::freetype::LcdMode) -> Result<Self> {
        let shader = LcdShaderInstanced::new(gl, mode)?;
        // On virgl, consecutive uploads to one VBO can replace data still
        // being consumed by the host, even across glFinish. Rotate distinct
        // names per batch. Storage is allocated only as each slot is used.
        // SAFETY: the renderer's GL context is current during setup.
        let renderer = unsafe { gl.get_parameter_string(glow::RENDERER) };
        let count = if renderer.starts_with("virgl") { 16 } else { 1 };
        let mut buffers = Vec::with_capacity(count);
        for _ in 0..count {
            let buffer = Self::instance_buffer(gl).inspect_err(|_| {
                Self::destroy_buffers(gl, &buffers);
                shader.destroy(gl);
            })?;
            buffers.push(buffer);
        }

        info!("LCD instanced text renderer initialized (56 bytes per instance, {count} buffers)");
        Ok(Self {
            shader,
            uniforms: Cell::new(None),
            buffers,
            next_buffer: Cell::new(0),
            instances: Vec::new(),
            box_lines: Default::default(),
            has_translucent_rect: false,
            background_pixels: Vec::new(),
            background_copy: None,
            // Only llvmpipe showed a consistent win over instancing.
            copy_disabled: !renderer.starts_with("llvmpipe"),
            default_bg: [0.0, 0.0, 0.0],
            subpixel_bgr: false,
            gamma: LCD_DEFAULT_GAMMA,
            stem_darkening: 0.0,
            contrast: LCD_DEFAULT_CONTRAST,
            fringe_reduction: 0.1,
            rotation: 0,
        })
    }

    fn instance_buffer(gl: &glow::Context) -> Result<InstanceBuffer> {
        let (vao, vbo) = super::vertex_buffers(gl)?;
        // SAFETY: each VAO captures its own VBO with the Instance layout above.
        unsafe {
            gl.bind_vertex_array(Some(vao));

            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            // flush() supplies the full buffer with glBufferData on every draw.

            let stride = std::mem::size_of::<Instance>() as i32;

            // a_pos_size: location=0, vec4 (position xy, size wh)
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 4, glow::FLOAT, false, stride, 0);
            gl.vertex_attrib_divisor(0, 1); // per-instance

            // a_uv_pos_size: location=1, vec4 (uv position, uv size)
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 4, glow::UNSIGNED_SHORT, false, stride, 16);
            gl.vertex_attrib_divisor(1, 1);

            // a_fg_color: location=2, vec4
            gl.enable_vertex_attrib_array(2);
            gl.vertex_attrib_pointer_f32(2, 4, glow::FLOAT, false, stride, 24);
            gl.vertex_attrib_divisor(2, 1);

            // a_bg_color: location=3, vec3
            gl.enable_vertex_attrib_array(3);
            gl.vertex_attrib_pointer_f32(3, 3, glow::FLOAT, false, stride, 40);
            gl.vertex_attrib_divisor(3, 1);

            // a_lcd_disable: location=4, float
            gl.enable_vertex_attrib_array(4);
            gl.vertex_attrib_pointer_f32(4, 1, glow::FLOAT, false, stride, 52);
            gl.vertex_attrib_divisor(4, 1);

            gl.bind_vertex_array(None);
        }
        Ok((vao, vbo))
    }

    pub fn set_rotation(&mut self, rotation: u32) {
        self.rotation = rotation;
    }

    pub fn set_bg_color(&mut self, r: f32, g: f32, b: f32) {
        self.default_bg = [r, g, b];
    }

    pub fn set_subpixel_bgr(&mut self, bgr: bool) {
        self.subpixel_bgr = bgr;
    }

    pub fn set_gamma(&mut self, gamma: f32) {
        self.gamma = if gamma.is_finite() && gamma > 0. { gamma } else { 1. };
    }

    pub fn set_stem_darkening(&mut self, strength: f32) {
        self.stem_darkening = strength;
    }

    pub fn set_contrast(&mut self, contrast: f32) {
        self.contrast = if contrast.is_finite() { contrast } else { 1. };
    }

    pub fn set_fringe_reduction(&mut self, reduction: f32) {
        self.fringe_reduction = reduction;
    }

    pub fn begin(&mut self) {
        self.instances.clear();
        self.has_translucent_rect = false;
    }

    /// Whether anything added since `start` lies outside these pixel rows.
    pub(crate) fn leaves_row(&self, start: usize, top: f32, bottom: f32) -> bool {
        self.instances[start..].iter().any(|i| i.rect[1] < top || i.rect[1] + i.rect[3] > bottom)
    }

    pub(crate) fn instance_count(&self) -> usize {
        self.instances.len()
    }

    /// Mark the pixel columns where these glyphs have ink in a band of rows.
    pub(crate) fn mark_ink(
        &self, glyphs: std::ops::Range<usize>, [top, bottom]: [f32; 2], ink: &mut [bool], atlas: &LcdGlyphAtlas,
    ) {
        for glyph in &self.instances[glyphs] {
            let [x, y, w, h] = glyph.rect;
            // Rectangles have an empty atlas extent.
            if glyph.atlas[2] == 0 || y >= bottom || y + h <= top || x + w <= 0. { continue; }
            let [ax, ay, aw, ah] = glyph.atlas.map(|v| f32::from(v) / 2.);
            let rows = (top.max(y) - y) as usize..(bottom.min(y + h) - y).ceil() as usize;
            if (aw, ah) == (w, h) && x >= 0. && x.fract() == 0. {
                for row in rows {
                    atlas.mark_ink([ax as usize, ay as usize + row], w as usize, ink.get_mut(x as usize..).unwrap_or_default());
                }
                continue;
            }
            for col in 0..w as usize {
                let offset = x + col as f32;
                let Some(mark) = ink.get_mut(offset as usize).filter(|_| offset >= 0.) else { continue };
                let u = ax + (col as f32 + 0.5) * aw / w;
                *mark |= rows.clone().any(|row| {
                    atlas.has_ink(u as usize, (ay + (row as f32 + 0.5) * ah / h) as usize)
                });
            }
        }
    }

    /// Keep OSC 66 glyphs inside the assigned cells, including under a block cursor.
    pub(crate) fn fit_text_width(&mut self, start: usize, origin: f32, width: f32) {
        let glyphs = &mut self.instances[start..];
        let left = glyphs.iter().map(|g| g.rect[0]).fold(f32::INFINITY, f32::min);
        let right = glyphs.iter().map(|g| g.rect[0] + g.rect[2]).fold(f32::NEG_INFINITY, f32::max);
        if right <= left { return; }
        let scale = width / (right - left);
        for glyph in glyphs {
            let x = origin + (glyph.rect[0] - left) * scale;
            let scaled_w = glyph.rect[2] * scale;
            glyph.rect[0] = x.round();
            let rounded_w = (x + scaled_w).round() - glyph.rect[0];
            glyph.rect[2] = if glyph.rect[2] > 0.0 { rounded_w.max(1.0) } else { 0.0 };
            glyph.lcd_disable = glyph.lcd_disable.max(1.0);
        }
    }

    // A shaped glyph can start several cells before its source column.
    // Split unscaled glyphs in submission order at real background
    // changes. Keep both the original pixel origin and the half-texel UVs.
    // The glyphs already have the colors of their own cell in `col`.
    pub(crate) fn split_cell_glyph(
        &mut self,
        start: usize,
        origin: f32,
        cell_w: f32,
        cols: usize,
        col: usize,
        mut background: impl FnMut(usize) -> ([f32; 3], f32),
    ) {
        if cols == 0 { return; }
        // Most of them stay inside it.
        let (left, right) = (origin.round() + col as f32 * cell_w, origin.round() + (col + 1) as f32 * cell_w);
        if self.instances[start..].iter().all(|g| g.rect[0] >= left && g.rect[0] + g.rect[2] <= right) { return; }
        let mut index = start;
        while index < self.instances.len() {
            index = self.split_glyph(index, origin, cell_w, cols, &mut background);
        }
    }

    fn split_glyph(
        &mut self,
        start: usize,
        origin: f32,
        cell_w: f32,
        cols: usize,
        background: &mut impl FnMut(usize) -> ([f32; 3], f32),
    ) -> usize {
        let mut index = start;
        let mut part = self.instances[start];
        debug_assert_eq!(part.rect[2] * 2.0, f32::from(part.atlas[2]));
        let origin = origin.round();
        let left = part.rect[0];
        let end = left + part.rect[2];
        let first = (((left - origin) / cell_w).floor() as usize).min(cols - 1);
        let last = ((((end - 1.0) - origin) / cell_w).floor() as usize).min(cols - 1);
        let curved = part.lcd_disable == CURVE_TONE;
        let mut colors = |col| {
            let (bg, mix) = background(col);
            (bg, if curved { CURVE_TONE } else { mix })
        };
        (part.bg, part.lcd_disable) = colors(first);
        self.instances[start] = part;
        for col in first + 1..=last {
            let (bg, mix) = colors(col);
            if bg == part.bg && mix == part.lcd_disable {
                continue;
            }
            let x = (origin + col as f32 * cell_w).round();
            let width = x - part.rect[0];
            let texels = (width as u16) * 2;
            let prev = &mut self.instances[index];
            prev.rect[2] = width;
            prev.atlas[2] = texels;
            part.rect[0] = x;
            part.rect[2] -= width;
            part.atlas[0] += texels;
            part.atlas[2] -= texels;
            part.bg = bg;
            part.lcd_disable = mix;
            index += 1;
            self.instances.insert(index, part);
        }
        index + 1
    }

    /// Add a character with specific background and LCD disable flag
    pub fn push_char_with_bg(
        &mut self,
        ch: char,
        x: f32,
        y: f32,
        fg: [f32; 4],
        bg: [f32; 3],
        lcd_disable: f32,
        atlas: &LcdGlyphAtlas,
    ) {

        let x_frac = x.fract();
        let x_frac = if x_frac < 0.0 { x_frac + 1.0 } else { x_frac };

        let glyph = match atlas.get_glyph_phased(ch, x_frac) {
            Some(g) => g,
            None => return,
        };

        let phase_offset = atlas.phase_offset(x_frac);

        // Fix underscore position: don't let it go too far below baseline
        if ch == '_' && glyph.bearing_y < 0.0 {
            let min_bearing = -(atlas.ascent * 0.06);
            let adjusted_bearing = glyph.bearing_y.max(min_bearing);
            self.push_glyph_info_with_adjusted_bearing(
                glyph,
                x + phase_offset,
                y,
                adjusted_bearing,
                fg,
                bg,
                lcd_disable,
            );
        } else {
            self.push_glyph_info(glyph, x + phase_offset, y, fg, bg, lcd_disable);
        }
    }

    /// Add text string (using default background, LCD enabled)
    #[cfg(test)]
    pub fn push_text(&mut self, text: &str, x: f32, y: f32, fg: [f32; 4], atlas: &LcdGlyphAtlas) {
        self.push_text_with_bg_lcd(text, x, y, fg, self.default_bg, 0.0, atlas);
    }

    /// Add text string with specific background (LCD enabled)
    pub fn push_text_with_bg(
        &mut self,
        text: &str,
        x: f32,
        y: f32,
        fg: [f32; 4],
        bg: [f32; 3],
        atlas: &LcdGlyphAtlas,
    ) {
        self.push_text_with_bg_lcd(text, x, y, fg, bg, 0.0, atlas);
    }

    /// Add text string with specific background and LCD disable flag
    pub fn push_text_with_bg_lcd(
        &mut self,
        text: &str,
        x: f32,
        y: f32,
        fg: [f32; 4],
        bg: [f32; 3],
        lcd_disable: f32,
        atlas: &LcdGlyphAtlas,
    ) {
        self.push_text_with_bg_lcd_styled(text, x, y, fg, bg, lcd_disable, crate::font::lcd_atlas::FontStyle::Regular, atlas);
    }

    /// Add text string with specific style (bold/italic/bold_italic)
    pub fn push_text_with_bg_lcd_styled(
        &mut self,
        text: &str,
        x: f32,
        y: f32,
        fg: [f32; 4],
        bg: [f32; 3],
        lcd_disable: f32,
        style: crate::font::lcd_atlas::FontStyle,
        atlas: &LcdGlyphAtlas,
    ) {
        let mut cursor_x = x;
        for ch in text.chars() {
            if crate::font::lcd_atlas::is_selector(ch) { continue; }
            let x_frac = cursor_x.fract();
            let x_frac = if x_frac < 0.0 { x_frac + 1.0 } else { x_frac };

            if let Some(glyph) = atlas.get_glyph_styled(ch, x_frac, style) {
                let phase_offset = atlas.phase_offset(x_frac);

                if ch == '_' && glyph.bearing_y < 0.0 {
                    let min_bearing = -(atlas.ascent * 0.06);
                    let adjusted_bearing = glyph.bearing_y.max(min_bearing);
                    self.push_glyph_info_with_adjusted_bearing(
                        glyph,
                        cursor_x + phase_offset,
                        y,
                        adjusted_bearing,
                        fg,
                        bg,
                        lcd_disable,
                    );
                } else {
                    self.push_glyph_info(glyph, cursor_x + phase_offset, y, fg, bg, lcd_disable);
                }
                cursor_x += glyph.advance;
            } else {
                cursor_x += atlas.cell_width;
            }
        }
    }

    /// Add glyph by GlyphInfo directly (for ligature rendering via text shaper)
    /// Bypasses character lookup - uses pre-resolved glyph info
    pub fn push_glyph_with_info(
        &mut self,
        glyph: &GlyphInfo,
        x: f32,
        y: f32,
        fg: [f32; 4],
        bg: [f32; 3],
        lcd_disable: f32,
    ) {
        self.push_glyph_info(glyph, x, y, fg, bg, lcd_disable);
    }

    /// Add glyph info as instance data
    fn push_glyph_info(
        &mut self,
        glyph: &GlyphInfo,
        x: f32,
        y: f32,
        fg: [f32; 4],
        bg: [f32; 3],
        lcd_disable: f32,
    ) {
        self.push_glyph_info_internal(glyph, x, y, glyph.bearing_y, fg, bg, lcd_disable);
    }

    /// Add glyph with adjusted bearing_y (for underscore position fix)
    fn push_glyph_info_with_adjusted_bearing(
        &mut self,
        glyph: &GlyphInfo,
        x: f32,
        y: f32,
        bearing_y_override: f32,
        fg: [f32; 4],
        bg: [f32; 3],
        lcd_disable: f32,
    ) {
        self.push_glyph_info_internal(glyph, x, y, bearing_y_override, fg, bg, lcd_disable);
    }

    /// Internal: add glyph info as instance data
    fn push_glyph_info_internal(
        &mut self,
        glyph: &GlyphInfo,
        x: f32,
        y: f32,
        bearing_y: f32,
        fg: [f32; 4],
        bg: [f32; 3],
        lcd_disable: f32,
    ) {
        if glyph.width == 0 || glyph.height == 0 {
            return;
        }

        // Position and size
        let gx = round_px(x + glyph.bearing_x);
        let gy = round_px(y - bearing_y);

        let gw = glyph.width as f32;
        let gh = glyph.height as f32;

        self.instances.push(Instance {
            rect: [gx, gy, gw, gh],
            atlas: glyph.atlas,
            fg,
            bg,
            lcd_disable: if glyph.curve_tone { CURVE_TONE } else { lcd_disable },
        });
    }

    /// Add glyph scaled to specific size (for Powerline characters)
    #[cfg(test)]
    pub fn push_glyph_scaled(
        &mut self,
        glyph: &GlyphInfo,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fg: [f32; 4],
        bg: [f32; 3],
        lcd_disable: f32,
        _atlas: &LcdGlyphAtlas,
    ) {
        if glyph.width == 0 || glyph.height == 0 {
            return;
        }

        self.instances.push(Instance {
            rect: [x, y, w, h],
            atlas: glyph.atlas,
            fg,
            bg,
            lcd_disable: if glyph.curve_tone { CURVE_TONE } else { lcd_disable },
        });
    }

    /// Use the same analytic coverage under a block cursor and in the row.
    pub(crate) fn push_cell_mask(
        &mut self, shape: crate::drawing::cell_mask::Shape, [x, y, w, h]: [f32; 4],
        fg: [f32; 4], bg: [f32; 3], atlas: &mut LcdGlyphAtlas,
    ) {
        let (w, h) = (w as u32, h as u32);
        if let Some(glyph) = atlas.cell_mask(shape, w, h) {
            self.push_glyph_with_info(&glyph, x, y, fg, bg, CELL_MASK);
            return;
        }
        // Preserve this frame even when the atlas needs recycling.
        for py in 0..h {
            for px in 0..w {
                let a = shape.coverage(w, h, px, py);
                if a > 0. {
                    let ink = [fg[0], fg[1], fg[2], fg[3] * a];
                    self.push_rect_with_bg(x + px as f32, y + py as f32, 1., 1., ink, bg, atlas);
                }
            }
        }
    }

    /// Add rectangle (using default background)
    pub fn push_rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [f32; 4],
        atlas: &LcdGlyphAtlas,
    ) {
        if color[3] <= 0. { return; }
        self.push_rect_with_bg(x, y, w, h, color, self.default_bg, atlas);
        if color[3] < 1. {
            // Explicit push_rect_with_bg calls use analytic coverage over
            // a known background and must stay on the normal LCD path.
            self.has_translucent_rect = true;
            self.instances.last_mut().unwrap().lcd_disable = -1.;
        }
    }

    /// Add a border character made of straight lines, if this is one
    pub fn push_box_lines(&mut self, ch: char, [x, y, w, h]: [f32; 4], light: f32, color: [f32; 4], atlas: &LcdGlyphAtlas) -> bool {
        let shape = self.box_lines.get(ch, w, h, atlas.cell_width, light);
        for &[dx, dy, w, h] in shape.rects() {
            // Only a line from the left edge can continue the cell before it.
            if dx != 0. || !self.extend_line(x, y + dy, w, h, color) { self.push_rect(x + dx, y + dy, w, h, color, atlas); }
        }
        !shape.rects().is_empty()
    }

    /// Continue the same opaque line that ends at `x`.
    fn extend_line(&mut self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) -> bool {
        // A double line has two rails for each cell.
        let start = self.instances.len().saturating_sub(2);
        for line in self.instances[start..].iter_mut().rev() {
            if line.rect[1] == y && line.rect[3] == h && line.rect[0] + line.rect[2] == x
                && line.atlas == SOLID && line.fg == color && color[3] == 1.
            {
                line.rect[2] += w;
                return true;
            }
            if line.atlas != SOLID { break; }
        }
        false
    }

    /// Add rectangle with specific background
    pub fn push_rect_with_bg(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fg: [f32; 4],
        bg: [f32; 3],
        _atlas: &LcdGlyphAtlas,
    ) {
        self.instances.push(Instance {
            rect: [x, y, w, h],
            atlas: SOLID,
            fg,
            bg,
            lcd_disable: 0.,
        });
    }

    #[cfg(test)]
    pub(crate) fn enable_background_benchmark(&mut self) {
        self.copy_disabled = false;
    }

    /// Replace a dense, opaque background pass with one texel per cell.
    /// Keep the original instances until the copy succeeds. Missing cells
    /// (plain rows, transitions), fractional boundaries and overlays need
    /// the ordinary draw order.
    pub fn draw_dense_background(&mut self, gl: &glow::Context, target: Option<&super::Fbo>,
        height: u32, (cols, rows): (usize, usize), [left, top, cw, ch]: [f32; 4]) -> bool
    {
        if self.copy_disabled || self.instances.len() < 2048 || self.instances.len() * 2 < cols * rows
            || self.rotation != 0 || self.contrast < 1.
            || cols > 2048 || rows > 2048 || cw < 1. || ch < 1.
            || [left, top, cw, ch].iter().any(|x| x.fract() != 0.)
        {
            return false;
        }
        let pixels = &mut self.background_pixels;
        pixels.clear();
        pixels.reserve(cols * rows);
        let mut x = left;
        let mut y = top;
        let right = left + cols as f32 * cw;
        for instance in &self.instances {
            let [px, py, width, h] = instance.rect;
            if px != x || py != y || h != ch || instance.fg[3] != 1.
                || width <= 0. || x + width > right || instance.atlas != SOLID
            {
                return false;
            }
            let count = if width == cw { 1 } else { (width / cw) as usize };
            if width != count as f32 * cw { return false; }
            // Avoid ambiguous rounding on half-byte boundaries in
            // the text shader's sRGB round trip.
            let scaled = instance.fg.map(|v| v * 255.);
            let color = scaled.map(|v| (v + 0.5) as u8);
            if (0..3).any(|i| (scaled[i] - color[i] as f32).abs() > 0.49) {
                return false;
            }
            pixels.resize(pixels.len() + count, color);
            x += width;
            if x == right {
                x = left;
                y += ch;
            }
        }
        if pixels.len() != cols * rows { return false; }

        // SAFETY: the current context owns both objects. The validated
        // grid supplies exactly w*h RGBA8 texels. Restore the read target
        // before handing back control to the text and image passes.
        unsafe {
            let (texture, framebuffer) = match self.background_copy {
                Some(pair) => pair,
                None => {
                    self.copy_disabled = true;
                    let Ok(texture) = gl.create_texture() else { return false };
                    let Ok(framebuffer) = gl.create_framebuffer() else {
                        gl.delete_texture(texture);
                        return false;
                    };
                    self.copy_disabled = false;
                    self.background_copy = Some((texture, framebuffer));
                    (texture, framebuffer)
                }
            };
            let (w, h) = (cols as i32, rows as i32);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0,
                glow::RGBA, glow::UNSIGNED_BYTE, Some(bytemuck_cast_slice(pixels)));
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(framebuffer));
            gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D, Some(texture), 0);
            // CPU rows start at the top. Reverse Y during nearest expansion.
            let y = height as i32 - top as i32;
            gl.blit_framebuffer(0, 0, w, h, left as i32, y, right as i32, y - h * ch as i32,
                glow::COLOR_BUFFER_BIT, glow::NEAREST);
            if let Some(fbo) = target { fbo.bind(gl); } else { super::Fbo::unbind(gl); }
            self.copy_disabled = gl.get_error() != glow::NO_ERROR;
        }
        if self.copy_disabled { return false; }
        self.instances.clear();
        true
    }

    pub fn flush_over_video(&self, gl: &glow::Context, atlas: &LcdGlyphAtlas, width: u32, height: u32) {
        if self.instances.is_empty() { return; }
        self.shader.bind(gl);
        // SAFETY: flush keeps this program bound. Restore its default for UI draws.
        unsafe { gl.uniform_1_i32(Some(&self.shader.u_over_video), 1); }
        self.flush(gl, atlas, width, height);
        unsafe { gl.uniform_1_i32(Some(&self.shader.u_over_video), 0); }
    }

    /// Exercise the same texture format and shader as the first window draw.
    /// Called only in a new surfaceless context with no pending instances.
    pub(crate) fn prime(&mut self, gl: &glow::Context, mode: crate::font::freetype::LcdMode) {
        if !gl.supported_extensions().contains("GL_EXT_texture_format_BGRA8888") { return; }
        // SAFETY: this worker owns the current context. Release every
        // temporary object before handing it back to the display thread.
        unsafe {
            let Ok(dst) = gl.create_texture() else { return };
            let _dst = super::Cleanup::new(|| gl.delete_texture(dst));
            let Ok(fb) = gl.create_framebuffer() else { return };
            let _fb = super::Cleanup::new(|| {
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                gl.delete_framebuffer(fb);
            });
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
            gl.bind_texture(glow::TEXTURE_2D, Some(dst));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::BGRA as i32, 1, 1, 0,
                glow::BGRA, glow::UNSIGNED_BYTE, None);
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D, Some(dst), 0);
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE { return; }
            let Ok(tex) = LcdGlyphAtlas::solid_texture(gl, mode) else { return };
            let _tex = super::Cleanup::new(|| gl.delete_texture(tex));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            self.instances.push(Instance {
                rect: [0., 0., 1., 1.], atlas: SOLID,
                fg: [0., 0., 0., 1.], bg: [0.; 3], lcd_disable: 0.,
            });
            gl.viewport(0, 0, 1, 1);
            self.draw(gl, 1, 1);
            crate::latency::startup_mark("worker_draw");
            self.instances.clear();
        }
    }

    /// Upload and draw
    pub fn flush(&self, gl: &glow::Context, atlas: &LcdGlyphAtlas, width: u32, height: u32) {
        if self.instances.is_empty() {
            return;
        }

        atlas.bind(gl, 0);
        self.draw(gl, width, height);
    }

    fn draw(&self, gl: &glow::Context, width: u32, height: u32) {
        unsafe {
            gl.disable(glow::BLEND);

            self.shader.bind(gl);

            let uniforms = TextUniforms {
                viewport: (width, height, self.rotation),
                tone: [self.gamma, self.stem_darkening, self.contrast, self.fringe_reduction],
                bgr: self.subpixel_bgr,
            };
            if self.uniforms.get() != Some(uniforms) {
                let projection = shader::ortho_projection_rotated(width as f32, height as f32, self.rotation);
                self.shader.set_projection(gl, &projection);
                self.shader.set_gamma(gl, self.gamma);
                self.shader.set_stem_darkening(gl, self.stem_darkening);
                self.shader.set_contrast(gl, self.contrast);
                self.shader.set_fringe_reduction(gl, self.fringe_reduction);
                self.shader.set_subpixel_bgr(gl, self.subpixel_bgr);
                self.shader.set_atlas_unit(gl, 0);
                self.uniforms.set(Some(uniforms));
            }

            let draw = |instances: &[Instance]| {
                for batch in instances.chunks(MAX_TEXT_QUADS) {
                    let slot = self.next_buffer.get();
                    let (vao, vbo) = self.buffers[slot];
                    self.next_buffer.set((slot + 1) % self.buffers.len());
                    gl.bind_vertex_array(Some(vao));
                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
                    // Fresh storage each upload: the previous draw may still read the old one.
                    gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytemuck_cast_slice(batch), glow::STREAM_DRAW);
                    gl.draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, 4, batch.len() as i32);
                }
            };
            if self.has_translucent_rect {
                gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA,
                    glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
                for run in self.instances.chunk_by(|a, b| (a.lcd_disable < 0.) == (b.lcd_disable < 0.)) {
                    if run[0].lcd_disable < 0. { gl.enable(glow::BLEND); }
                    else { gl.disable(glow::BLEND); }
                    draw(run);
                }
            } else {
                draw(&self.instances);
            }

            gl.bind_vertex_array(None);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
    }

    fn destroy_buffers(gl: &glow::Context, buffers: &[InstanceBuffer]) {
        for &(vao, vbo) in buffers {
            // SAFETY: only fully initialized pairs from this context are stored.
            unsafe {
                gl.delete_vertex_array(vao);
                gl.delete_buffer(vbo);
            }
        }
    }

    pub fn destroy(&self, gl: &glow::Context) {
        if let Some((texture, framebuffer)) = self.background_copy {
            unsafe {
                gl.delete_framebuffer(framebuffer);
                gl.delete_texture(texture);
            }
        }
        Self::destroy_buffers(gl, &self.buffers);
        self.shader.destroy(gl);
    }
}

use super::bytemuck_cast_slice;

#[cfg(test)]
mod tests {
    #[test]
    fn positions_round_like_the_standard_library() {
        for bits in (0..8192f32.to_bits()).step_by(97) {
            let x = f32::from_bits(bits);
            for x in [x, -x] { assert_eq!(super::round_px(x), x.round(), "{x}"); }
        }
        for power in 0..31 {
            let x = (1u32 << power) as f32;
            for x in [x.next_down(), x, x.next_up()] {
                assert_eq!(super::round_px(x), x.round());
                assert_eq!(super::round_px(-x), (-x).round());
            }
        }
        for half in -20000..20000 {
            let x = half as f32 / 2.;
            for x in [x, x.next_up(), x.next_down()] { assert_eq!(super::round_px(x), x.round(), "{x}"); }
        }
    }
}
