//! Opt-in render completion benchmark. No seat, VT, window or display server.
use crate::font::{
    freetype::{HintingMode, LcdFilterMode, LcdMode},
    lcd_atlas::LcdGlyphAtlas,
};
use glow::HasContext;
use khronos_egl as egl;
use std::time::Instant;

// The benchmark terminates the shared display after its worker exits.
// Keep other tests alive in parallel, but never during termination.
static DISPLAY_USE: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn bench_egl() -> &'static BenchEgl {
    static EGL: std::sync::OnceLock<BenchEgl> = std::sync::OnceLock::new();
    // SAFETY: keep the system library loaded through driver thread teardown.
    EGL.get_or_init(|| unsafe { BenchEgl::load_required().unwrap() })
}

#[test]
#[ignore = "requires Mesa surfaceless EGL and a monospace font"]
fn bench_gpu_text() -> anyhow::Result<()> {
    let _exclusive = DISPLAY_USE.write().unwrap_or_else(|e| e.into_inner());
    let egl = bench_egl();
    // Let thread-local driver destructors run while the display is alive.
    // Some WSL drivers unload their callbacks during eglTerminate.
    let result = std::thread::spawn(move || render_text(egl)).join();
    let display = surfaceless(egl)?;
    egl.terminate(display)?;
    result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

type BenchEgl = egl::DynamicInstance<egl::EGL1_5>;

fn surfaceless(egl: &BenchEgl) -> anyhow::Result<egl::Display> {
    const SURFACELESS_MESA: u32 = 0x31dd;
    // SAFETY: EGL_MESA_platform_surfaceless requires the default native display.
    Ok(unsafe {
        egl.get_platform_display(SURFACELESS_MESA, std::ptr::null_mut(), &[egl::ATTRIB_NONE])?
    })
}

struct BenchContext<'a> {
    egl: &'a BenchEgl,
    display: egl::Display,
    ctx: egl::Context,
    surface: Option<egl::Surface>,
}

impl Drop for BenchContext<'_> {
    fn drop(&mut self) {
        // Also run when a graphics assertion unwinds or setup fails.
        let unbind = self.egl.make_current(self.display, None, None, None);
        let surface = self.surface.map_or(Ok(()), |s| self.egl.destroy_surface(self.display, s));
        let context = self.egl.destroy_context(self.display, self.ctx);
        let release = self.egl.release_thread();
        if !std::thread::panicking() {
            unbind.and(surface).and(context).and(release).expect("EGL test cleanup");
        }
    }
}

fn bench_context(egl: &BenchEgl, width: i32, height: i32) -> anyhow::Result<BenchContext<'_>> {
    let display = surfaceless(egl)?;
    egl.initialize(display)?;
    egl.bind_api(egl::OPENGL_ES_API)?;
    let config = egl
        .choose_first_config(
            display,
            &[
                egl::SURFACE_TYPE,
                egl::PBUFFER_BIT,
                egl::RENDERABLE_TYPE,
                egl::OPENGL_ES3_BIT,
                egl::RED_SIZE,
                8,
                egl::GREEN_SIZE,
                8,
                egl::BLUE_SIZE,
                8,
                egl::NONE,
            ],
        )?
        .expect("GLES3 pbuffer config");
    let ctx = egl.create_context(
        display,
        config,
        None,
        &[egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE],
    )?;
    let mut current = BenchContext { egl, display, ctx, surface: None };
    let surface = egl.create_pbuffer_surface(
        display,
        config,
        &[egl::WIDTH, width, egl::HEIGHT, height, egl::NONE],
    )?;
    current.surface = Some(surface);
    egl.make_current(display, Some(surface), Some(surface), Some(ctx))?;
    Ok(current)
}

fn render_text(egl: &BenchEgl) -> anyhow::Result<()> {
    const W: u32 = 1024;
    const H: u32 = 768;
    let _current = bench_context(egl, W as i32, H as i32)?;
    // SAFETY: the GLES3 context stays current on this thread for all GL
    // calls. Readback storage covers the complete RGBA8 surface.
    unsafe {
        let gl = glow::Context::from_loader_function(|name| {
            egl.get_proc_address(name)
                .map_or(std::ptr::null(), |f| f as *const _)
        });
        let renderer = gl.get_parameter_string(glow::RENDERER);
        eprintln!("Renderer {renderer}");
        if let Ok(required) = std::env::var("BCON_EXPECT_RENDERER") {
            assert!(renderer.contains(&required), "expected {required}");
        }

        gl.viewport(0, 0, W as i32, H as i32);
        gl.clear_color(0., 0., 0., 1.);
        // The shadow fills the first index buffer. Its foreground must
        // still draw on top in the next batch.
        let mut ui = crate::gpu::UiRenderer::new(&gl)?;
        gl.clear(glow::COLOR_BUFFER_BIT);
        ui.begin();
        for _ in 0..255 {
            ui.push_rounded_rect(0., 0., 16., 16., 1., [1., 0., 0., 1.]);
        }
        ui.push_shadow_rounded_rect(32., 0., 16., 16., 1., [0., 1., 0., 1.],
            4., [0., 0., 1., 1.]);
        ui.flush(&gl, W, H);
        for (x, expected) in [(8, [255, 0, 0]), (52, [0, 0, 255]), (40, [0, 255, 0])] {
            let mut pixel = [0; 4];
            gl.read_pixels(x, H as i32 - 8, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut pixel));
            assert_eq!(pixel[..3], expected, "UI batch at x={x}");
        }
        ui.destroy(&gl);

        let line = "ABCDEFGHIJ0123456789".repeat(5);
        let check_upload = |mode| -> anyhow::Result<_> {
            let mut tr = crate::gpu::LcdTextRendererInstanced::new(&gl, mode)?;
            tr.prime(&gl, mode);
            gl.viewport(0, 0, W as i32, H as i32);
            assert_eq!(gl.get_error(), glow::NO_ERROR);
            assert_eq!(gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING), 0);
            tr.set_bg_color(0., 0., 0.);
            let font = crate::font::atlas::load_system_font()?;
            let font = crate::font::freetype::FtFont::load(
                crate::font::freetype::FaceSource::Memory(font),
                16,
                mode,
                LcdFilterMode::Default,
                None,
                HintingMode::Light,
            )?;
            let ids: Vec<_> = ('A'..='Z').filter_map(|ch| font.get_glyph_index(ch))
                .filter_map(|id| u16::try_from(id).ok()).collect();
            let mut atlas = LcdGlyphAtlas::new(
                &gl,
                font,
                16,
                None,
                None,
                mode,
                LcdFilterMode::Default,
                None,
                true,
                HintingMode::Light,
            )?;
            // Upload individual glyphs at nonzero atlas offsets and compare
            // against restoring the entire texture from the same CPU cache.
            tr.begin();
            for (index, glyph_id) in ids.into_iter().enumerate() {
                let key = crate::font::lcd_atlas::GlyphKey { font_idx: 0, glyph_id, joined: false };
                if let Some(info) = atlas.resolve_glyph_id(key) {
                    atlas.upload_if_dirty(&gl);
                    assert_eq!(gl.get_parameter_i32(glow::UNPACK_ROW_LENGTH), 0);
                    tr.push_glyph_with_info(&info, index as f32 * 20., 24., [1.; 4], [0.; 3], 0.);
                }
            }
            let read_text = |atlas: &LcdGlyphAtlas| {
                gl.clear(glow::COLOR_BUFFER_BIT);
                tr.flush(&gl, atlas, W, H);
                let mut pixels = vec![0; (W * H * 4) as usize];
                gl.read_pixels(0, 0, W as i32, H as i32, glow::RGBA, glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(&mut pixels));
                pixels
            };
            let partial = read_text(&atlas);
            if mode == LcdMode::Grayscale {
                assert!(partial.chunks_exact(4).all(|p| p[0] == p[1] && p[1] == p[2]),
                    "grayscale coverage must reach every color channel");
            }
            assert!(partial.chunks_exact(4).any(|pixel| pixel[0] > 64));
            atlas.invalidate();
            atlas.upload_if_dirty(&gl);
            assert!(partial == read_text(&atlas), "strided upload differs from full atlas");
            Ok((atlas, tr))
        };
        let (mut gray, mut gray_renderer) = check_upload(LcdMode::Grayscale)?;
        check_tone(&gl, &mut gray, &mut gray_renderer, LcdMode::Grayscale);
        gray.destroy(&gl);
        gray_renderer.destroy(&gl);
        let (mut atlas, mut tr) = check_upload(LcdMode::LcdHorizontal)?;
        check_block_cursor(&mut tr, &mut atlas);

        // Include run construction and packing in both measurements.
        // Force the candidate on other drivers to recheck the default.
        tr.enable_background_benchmark();
        let pixels = || {
            let mut data = vec![0; (W * H * 4) as usize];
            gl.read_pixels(0, 0, W as i32, H as i32, glow::RGBA, glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut data));
            assert_eq!(gl.get_error(), glow::NO_ERROR);
            data
        };
        for run in [128, 8, 2, 1] {
            let mut reference = None;
            for mode in ["quads", "adaptive"] {
                gl.clear(glow::COLOR_BUFFER_BIT);
                let mut samples = Vec::new();
                for frame in 0..120 {
                    let start = Instant::now();
                    tr.begin();
                    for y in 0..32 {
                        for x in (0..128).step_by(run) {
                            let on = (y + x / run + frame) % 2 == 0;
                            let color = if on { [0.25, 0.71, 0.123, 1.] } else { [0.2, 0.4, 0.6, 1.] };
                            tr.push_rect((x * 8) as f32, (y * 24) as f32, (run * 8) as f32,
                                24., color, &atlas);
                        }
                    }
                    if mode == "adaptive" {
                        let copied = tr.draw_dense_background(&gl, None, H, (128, 32), [0., 0., 8., 24.]);
                        assert_eq!(copied, run <= 2);
                    }
                    tr.flush(&gl, &atlas, W, H);
                    gl.finish();
                    if frame >= 20 { samples.push(start.elapsed()); }
                }
                samples.sort();
                eprintln!("bg run={run} {mode} p50 {:?} p95 {:?}", samples[49], samples[94]);
                let data = pixels();
                if let Some(expected) = reference {
                    assert!(data == expected, "background mismatch for run length {run}");
                }
                reference = Some(data);
            }
        }

        // Nonzero margins, an incomplete grid and the retained read target.
        let target = crate::gpu::Fbo::new(&gl, W, H)?;
        let mut reference = None;
        for adaptive in [false, true] {
            target.clear(&gl, 0., 0., 0., 1.);
            tr.begin();
            for y in 0..30 {
                for x in 0..120 {
                    let color = [x as f32 / 255., y as f32 / 255., 1., 1.];
                    tr.push_rect(8. + (x * 8) as f32, 11. + (y * 24) as f32, 8., 24., color, &atlas);
                }
            }
            if adaptive {
                let geometry = [8., 11., 8., 24.];
                for grid in [(121, 30), (120, 31)] {
                    assert!(!tr.draw_dense_background(&gl, Some(&target), H, grid, geometry));
                }
                assert!(tr.draw_dense_background(&gl, Some(&target), H, (120, 30), geometry));
            }
            tr.push_text("overlay", 18., 42., [1.; 4], &atlas);
            tr.flush(&gl, &atlas, W, H);
            let data = pixels();
            if let Some(expected) = reference {
                assert!(data == expected, "retained background with text differs");
            }
            reference = Some(data);
        }
        crate::gpu::Fbo::unbind(&gl);
        target.destroy(&gl);

        for rows in [1, 36] {
            let mut samples = Vec::new();
            for frame in 0..220 {
                let start = Instant::now();
                gl.clear(glow::COLOR_BUFFER_BIT);
                tr.begin();
                for row in 0..rows {
                    tr.push_text(
                        &line,
                        (frame % 2) as f32,
                        atlas.ascent + row as f32 * atlas.cell_height,
                        [1.; 4],
                        &atlas,
                    );
                }
                tr.flush(&gl, &atlas, W, H);
                gl.finish();
                if frame >= 20 {
                    samples.push(start.elapsed());
                }
            }
            let mut pixels = vec![0; (W * H * 4) as usize];
            gl.read_pixels(
                0,
                0,
                W as i32,
                H as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut pixels),
            );
            assert_eq!(gl.get_error(), glow::NO_ERROR);
            let ink = pixels.chunks_exact(4).filter(|p| p[0] > 64).count();
            assert!((500 * rows..20000 * rows).contains(&ink), "ink {ink}");
            if rows == 36 {
                // Keep the original instance buffer and UVs across multiple
                // texture reallocations, then compare the full framebuffer.
                for glyph_id in 1..=1800 {
                    atlas.ensure_glyph_id(crate::font::lcd_atlas::GlyphKey { font_idx: 0, glyph_id, joined: false });
                    if glyph_id % 200 == 0 { atlas.upload_if_dirty(&gl); }
                }
                gl.clear(glow::COLOR_BUFFER_BIT);
                tr.flush(&gl, &atlas, W, H);
                let mut after = vec![0; pixels.len()];
                gl.read_pixels(0, 0, W as i32, H as i32, glow::RGBA, glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(&mut after));
                assert!(pixels == after, "LCD atlas growth changed previously drawn glyphs");
            }
            samples.sort_unstable();
            eprintln!(
                "{rows}x100 glyphs p50 {:?} p95 {:?} p99 {:?} ink {ink}",
                samples[99], samples[189], samples[197]
            );
        }
        let first = crate::gpu::Fbo::new(&gl, W, H)?;
        check_streamed_rows(&gl, &mut tr, &atlas, &first);
        check_column_damage(&gl, &mut tr, &atlas, &first)?;

        // Compare the same changing lines with full redraw and two distinct
        // FBOs. Read back the last frame outside the timed section.
        let second = first.spare(&gl)?;
        let buffers = [first, second];
        let lines: Vec<_> = (0..37).map(|i| format!("{i:02} {}", &line[..96])).collect();
        let black = (0.0, 0.0, 0.0);
        for count in [12, 98] {
            for step in [1, 8, 30] {
                let mut reference = Vec::new();
                for mode in ["redraw", "copy", "ring"] {
                    let mut samples = Vec::new();
                    for buffer in &buffers {
                        buffer.clear(&gl, 0., 0., 0., 1.);
                    }
                    for frame in 0..120 {
                        let start = Instant::now();
                        let ring = mode == "ring";
                        let offset = if ring { frame * step % 37 } else { 0 };
                        let dst = &buffers[if ring { 0 } else { frame % 2 }];
                        dst.bind(&gl);
                        let first = if mode != "redraw" && frame > 0 {
                            if !ring {
                                dst.copy_rows(
                                    &gl,
                                    &buffers[1 - frame % 2],
                                    (0, 8, dst.size().0 as i32, 740),
                                    step as i32 * 20,
                                    Some(black),
                                );
                            }
                            let start_row = (37 - step + offset) % 37;
                            let n = step.min(37 - start_row);
                            let first = (0., (8 + start_row * 20) as f32, W as f32, (n * 20) as f32);
                            let wrap = (n < step).then_some((0., 8., W as f32, ((step - n) * 20) as f32));
                            dst.clear_regions(&gl, std::iter::once(first).chain(wrap), 0, black);
                            37 - step
                        } else {
                            dst.clear(&gl, 0., 0., 0., 1.);
                            0
                        };
                        tr.begin();
                        for row in first..37 {
                            tr.push_text(
                                &lines[(frame * step + row) % 37][..count],
                                8.,
                                8. + atlas.ascent + (((row + offset) % 37) * 20) as f32,
                                [1.; 4],
                                &atlas,
                            );
                        }
                        tr.flush(&gl, &atlas, W, H);
                        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
                        let top = H as i32 - 8;
                        let low = top - 740;
                        let cut = offset as i32 * 20;
                        gl.blit_framebuffer(
                            0,
                            low,
                            W as i32,
                            top - cut,
                            0,
                            low + cut,
                            W as i32,
                            top,
                            glow::COLOR_BUFFER_BIT,
                            glow::NEAREST,
                        );
                        if cut > 0 {
                            gl.blit_framebuffer(
                                0,
                                top - cut,
                                W as i32,
                                top,
                                0,
                                low,
                                W as i32,
                                low + cut,
                                glow::COLOR_BUFFER_BIT,
                                glow::NEAREST,
                            );
                        }
                        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
                        gl.finish();
                        if frame >= 20 {
                            samples.push(start.elapsed());
                        }
                    }
                    let mut pixels = vec![0; (W * H * 4) as usize];
                    gl.read_pixels(
                        0,
                        0,
                        W as i32,
                        H as i32,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        glow::PixelPackData::Slice(&mut pixels),
                    );
                    assert_eq!(gl.get_error(), glow::NO_ERROR);
                    if mode != "redraw" {
                        assert!(pixels == reference, "{mode} scroll by {step} changed pixels at {count} characters");
                    } else {
                        assert!(pixels.chunks_exact(4).filter(|p| p[0] > 64).count() > 2000);
                        reference = pixels;
                    }
                    samples.sort_unstable();
                    eprintln!(
                        "scroll {count} {step} {mode} p50 {:?} p95 {:?}",
                        samples[49], samples[94]
                    );
                }
            }
        }
        crate::gpu::Fbo::unbind(&gl);
        // Either target may be the spare after an odd number of scrolls.
        // Dropping either owner must preserve the surviving blit program.
        let [first, second] = buffers;
        first.destroy(&gl);
        check_pointer_restore(&gl, &second, W, H);
        let replacement = second.spare(&gl)?;
        for buffer in [second, replacement] {
            buffer.clear(&gl, 0., 1., 0., 1.);
            buffer.blit_to_screen(&gl, W, H, None);
            let mut pixel = [0; 4];
            gl.read_pixels(0, 0, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut pixel));
            assert_eq!(pixel[..3], [0, 255, 0]);
            buffer.destroy(&gl);
        }

        // Force a second emoji shelf and verify colors on both sides of
        // the growth boundary. No system emoji font is required.
        use crate::font::emoji::{EmojiAtlas, EmojiGlyph};
        let mut emoji = EmojiAtlas::new(None);
        let mut icons = crate::gpu::EmojiRenderer::new(&gl)?;
        let solid = |data| EmojiGlyph { width: 1, height: 1, data };
        let red = emoji.add_glyph(1, solid(vec![255, 0, 0, 255]), 16).unwrap();
        emoji.upload_if_dirty(&gl);
        icons.begin();
        icons.push_emoji(0., 0., 32., 32., red.uv_x, red.uv_y, red.uv_w, red.uv_h);
        let green = emoji.add_glyph(2, solid(vec![0, 255, 0, 255]), 16).unwrap();
        emoji.upload_if_dirty(&gl);
        assert_eq!(gl.get_parameter_i32(glow::UNPACK_ROW_LENGTH), 0);
        icons.push_emoji(64., 0., 32., 32., green.uv_x, green.uv_y, green.uv_w, green.uv_h);
        icons.flush(&gl, &emoji, W, H);
        let mut pixel = [0; 4];
        gl.read_pixels(80, H as i32 - 16, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(&mut pixel));
        assert_eq!(pixel[..3], [0, 255, 0]);
        // Derive the shelf capacity from the measured stride including padding.
        let per_shelf = ((1.0 - red.uv_w) / (green.uv_x - red.uv_x)).floor() as u16 + 1;
        assert!(green.uv_x > red.uv_x + red.uv_w);
        for id in 3..=per_shelf {
            emoji.add_glyph(id, solid(vec![0, 255, 0, 255]), 16).unwrap();
        }
        let blue = emoji.add_glyph(per_shelf + 1, solid(vec![0, 0, 255, 255]), 16).unwrap();
        assert!(blue.uv_y > 0.);
        icons.push_emoji(32., 0., 32., 32., blue.uv_x, blue.uv_y, blue.uv_w, blue.uv_h);
        emoji.upload_if_dirty(&gl);
        gl.clear(glow::COLOR_BUFFER_BIT);
        icons.flush(&gl, &emoji, W, H);
        for (x, rgb) in [(16, [255, 0, 0]), (48, [0, 0, 255])] {
            let mut pixel = [0; 4];
            gl.read_pixels(x, H as i32 - 16, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut pixel));
            assert_eq!(pixel[..3], rgb);
        }
        // Cross another shelf without growing the texture. Both ends of
        // the split upload must reach the GPU, including the nonzero x offset.
        for id in per_shelf + 2..2 * per_shelf {
            emoji.add_glyph(id, solid(vec![0, 255, 0, 255]), 16).unwrap();
        }
        emoji.upload_if_dirty(&gl);
        let tail = emoji.add_glyph(2 * per_shelf, solid(vec![255, 0, 0, 255]), 16).unwrap();
        let head = emoji.add_glyph(2 * per_shelf + 1, solid(vec![0, 0, 255, 255]), 16).unwrap();
        assert!(tail.uv_x > head.uv_x && tail.uv_y < head.uv_y);
        emoji.upload_if_dirty(&gl);
        assert_eq!(gl.get_parameter_i32(glow::UNPACK_ROW_LENGTH), 0);
        icons.begin();
        for (x, glyph) in [(0., tail), (32., head)] {
            icons.push_emoji(x, 0., 32., 32., glyph.uv_x, glyph.uv_y, glyph.uv_w, glyph.uv_h);
        }
        gl.clear(glow::COLOR_BUFFER_BIT);
        icons.flush(&gl, &emoji, W, H);
        for (x, rgb) in [(16, [255, 0, 0]), (48, [0, 0, 255])] {
            gl.read_pixels(x, H as i32 - 16, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut pixel));
            assert_eq!(pixel[..3], rgb);
        }
        icons.destroy(&gl);
        emoji.destroy(&gl);

        // A new image ID at the same size can reuse the previous allocation.
        // Read the framebuffer to catch stale pixels, including after a resize
        // and after losing the GPU cache.
        use crate::terminal::{Terminal, TerminalImage};
        let mut term = Terminal::for_test(80, 40);
        let mut renderer = crate::gpu::ImageRenderer::new(&gl)?;
        let clip = (8.25, 8.25, 32., 32.);
        for (quad, visible) in [
            ([41., 8., 20., 20.], false), ([0., 0., 8., 20.], false),
            ([9., 41., 20., 1.], false), ([9., 0., 1., 8.], false),
            ([40., 8., 20., 20.], true), ([8., 40., 1., 1.], true),
        ] {
            renderer.begin();
            renderer.draw_uv(1, quad, (0., 0., 1., 1.), None);
            assert_eq!(renderer.retain_visible(clip), visible);
        }
        for (id, size, rgba) in [
            (1, 64, [255, 0, 0, 255]),
            (2, 64, [0, 0, 255, 255]),
            (3, 32, [0, 255, 0, 255]),
            (4, 32, [255, 0, 255, 255]),
            (5, 512, [255, 255, 0, 255]),
            (6, 512, [0, 255, 255, 255]),
        ] {
            if id == 4 {
                renderer.invalidate_all(&gl);
            }
            term.images.remove(id - 1);
            let data = rgba.repeat((size * size) as usize);
            term.images.insert(TerminalImage::new(id, size, size, data));
            if id == 6 {
                // As after a PTY read, only the live ID remains dirty.
                term.grid.place_image(id, 0, size, size, 10, 20, crate::terminal::grid::ImageMode::Kitty { no_cursor_move: true, named: false }, 0, 0, 0, 0, 0, 0, 0, 0, 0);
                term.dirty_image_ids.insert(id);
                renderer.stage_replacement(&gl, 2, &mut term);
                assert!(term.dirty_image_ids.contains(&id), "cross-pane reuse");
                renderer.stage_replacement(&gl, 1, &mut term);
                assert!(!term.dirty_image_ids.contains(&id), "replacement was not staged");
            }
            renderer.sync_textures(&gl, |_, image| term.images.contains(image).then_some(false));
            renderer.begin();
            renderer.draw_uv(crate::gpu::image_key(1, id), [0., 0., W as f32, H as f32], (0., 0., 1., 1.), None);
            renderer.flush(&gl, W, H, &term.images);
            renderer.discard_retired(&gl);
            let mut pixel = [0; 4];
            gl.read_pixels(
                W as i32 / 2,
                H as i32 / 2,
                1,
                1,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut pixel),
            );
            assert_eq!(gl.get_error(), glow::NO_ERROR);
            assert_eq!(pixel, rgba);
        }
        // Replace several pane-scoped textures together, reversing the order
        // of their dimensions. Every new ID must fully replace the old pixels.
        renderer.invalidate_all(&gl);
        let before = renderer.allocations;
        for frame in 0..8u32 {
            renderer.sync_textures(&gl, |_, _| None);
            renderer.begin();
            for slot in 0..4u32 {
                let size = 64 * (1 + if frame % 2 == 0 { slot } else { 3 - slot });
                let id = 100 + frame * 4 + slot;
                let rgba = [frame as u8 * 20, slot as u8 * 60, 100, 255];
                term.images.insert(TerminalImage::new(id, size, 64, rgba.repeat(size as usize * 64)));
                renderer.draw_uv(crate::gpu::image_key(slot, id),
                    [slot as f32 * 64., 0., 64., 64.], (0., 0., 1., 1.), None);
            }
            renderer.flush(&gl, W, H, &term.images);
            renderer.discard_retired(&gl);
            let mut pixels = vec![0; 256 * 64 * 4];
            gl.read_pixels(0, H as i32 - 64, 256, 64, glow::RGBA, glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut pixels));
            for (i, p) in pixels.chunks_exact(4).enumerate() {
                assert_eq!(p, [frame as u8 * 20, (i % 256 / 64) as u8 * 60, 100, 255]);
            }
        }
        let allocations = renderer.allocations - before;
        eprintln!("replacement texture allocations {allocations}");
        assert_eq!(allocations, 4);
        renderer.destroy(&gl);
        check_image_edits(&gl, W, H)?;
        // A fully covered glyph or solid rule must reach black even on white.
        gl.viewport(0, 0, W as i32, H as i32);
        gl.clear_color(1., 1., 1., 1.);
        gl.clear(glow::COLOR_BUFFER_BIT);
        tr.begin();
        tr.push_rect_with_bg(0., 0., W as f32, H as f32, [0., 0., 0., 1.], [1.; 3], &atlas);
        tr.flush(&gl, &atlas, W, H);
        let mut solid = [0; 4];
        gl.read_pixels(0, 0, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(&mut solid));
        assert_eq!(solid[..3], [0; 3], "solid black on white");

        // Model the next glyph overlapping a red stroke and a green background.
        // The four RGB texels are blank, below the contrast cutoff, solid, blank.
        // Use a disposable region after all other atlas tests are complete.
        atlas.upload_test_strip(&gl, 4, &[0, 8, 255, 0]);
        let glyph = crate::font::lcd_atlas::GlyphInfo {
            atlas: [8, 0, 8, 2], width: 4, height: 1, ..Default::default()
        };
        for video in [false, true] {
            tr.begin();
            tr.push_rect(0., 0., 4., 1., [0., 1., 0., 1.], &atlas);
            tr.push_rect(0., 0., 2., 1., [1., 0., 0., 1.], &atlas);
            tr.push_glyph_scaled(&glyph, 0., 0., 4., 1., [1.; 4], [0.; 3], 0., &atlas);
            if video {
                tr.flush_over_video(&gl, &atlas, W, H);
            } else {
                tr.flush(&gl, &atlas, W, H);
            }
            let mut strip = [0; 16];
            gl.read_pixels(0, H as i32 - 1, 4, 1, glow::RGBA, glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut strip));
            assert_eq!(gl.get_error(), glow::NO_ERROR);
            assert_eq!(strip, [255,0,0,255, 255,0,0,255, 255,255,255,255, 0,255,0,255],
                "glyph margins must preserve prior ink and background (video={video})");
        }
        // The right cell owns a two-cell glyph with negative bearing.
        // A split must preserve the four original samples in their own
        // columns while changing only the destination cell background.
        let mut overhang = glyph;
        overhang.bearing_x = -2.;
        atlas.upload_test_strip(&gl, 4, &[255, 128, 128, 255]);
        let mut strips = Vec::new();
        for colors in [[0., 0.], [1., 1.], [0., 1.]] {
            tr.begin();
            let start = tr.instance_count();
            tr.push_glyph_with_info(&overhang, 2., 0., [1., 0., 0., 1.], [colors[1]; 3], 0.);
            tr.split_cell_glyph(start, 0., 2., 2, 2, |col| ([colors[col]; 3], 0.));
            assert_eq!(tr.instance_count(), if colors[0] == colors[1] { 1 } else { 2 });
            tr.flush(&gl, &atlas, W, H);
            let mut strip = [0; 16];
            gl.read_pixels(0, H as i32 - 1, 4, 1, glow::RGBA, glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut strip));
            strips.push(strip);
        }
        assert_ne!(strips[0], strips[1]);
        assert_eq!(strips[2][..8], strips[0][..8]);
        assert_eq!(strips[2][8..], strips[1][8..]);
        check_tone(&gl, &mut atlas, &mut tr, LcdMode::LcdHorizontal);
        if let Some(dir) = std::env::var_os("BCON_TEST_TEXT_DIR") {
            let dir = std::path::Path::new(&dir);
            std::fs::create_dir_all(dir)?;
            for (mode, name) in [(LcdMode::Grayscale, "r8"), (LcdMode::LcdHorizontal, "lcd")] {
                for size in [12, 14, 16, 20] {
                    capture_text(&gl, &dir.join(format!("{name}-{size}.png")), mode, Some(size))?;
                }
            }
        }
        if let Some(path) = std::env::var_os("BCON_TEST_TEXT_PNG") {
            capture_text(&gl, std::path::Path::new(&path), LcdMode::LcdHorizontal, None)?;
        }
        tr.destroy(&gl);
        atlas.destroy(&gl);
    }
    Ok(())
}

// Each equal-sized instance upload owns one row. If a later batch replaces
// an earlier one, the missing row stays black. No scrolling or blits here.
fn check_streamed_rows(
    gl: &glow::Context,
    tr: &mut crate::gpu::LcdTextRendererInstanced,
    atlas: &LcdGlyphAtlas,
    target: &crate::gpu::Fbo,
) {
    const COLS: usize = 96;
    const ROWS: usize = 120;
    let (w, h) = target.size();
    assert!(w as usize >= COLS * 10 && h as usize >= ROWS * 6);
    let mut pixels = vec![0; (w * h * 4) as usize];
    target.bind(gl);
    // Exercise queued draws within one frame and the benchmark's per-frame finish.
    for finish in [false, true] {
        target.clear(gl, 0., 0., 0., 1.);
        for row in 0..ROWS {
            tr.begin();
            let color = if row % 2 == 0 { [1., 0., 0., 1.] } else { [0., 1., 0., 1.] };
            for col in 0..COLS {
                tr.push_rect((col * 10) as f32, (row * 6) as f32, 8., 5., color, atlas);
            }
            tr.flush(gl, atlas, w, h);
            if finish {
                // SAFETY: the benchmark keeps the same context current throughout.
                unsafe { gl.finish() };
            }
        }
        // SAFETY: the bound RGBA8 framebuffer and destination have the same dimensions.
        unsafe {
            gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut pixels));
            assert_eq!(gl.get_error(), glow::NO_ERROR);
        }
        for row in 0..ROWS {
            let expected = if row % 2 == 0 { [255, 0, 0] } else { [0, 255, 0] };
            // GL readback starts at the bottom. Sample inside each rectangle.
            let y = h as usize - 1 - (row * 6 + 2);
            for col in 0..COLS {
                let i = (y * w as usize + col * 10 + 4) * 4;
                assert_eq!(pixels[i..i + 3], expected, "streamed row {row}, col {col}, finish={finish}");
            }
        }
    }
}

fn check_tone(
    gl: &glow::Context,
    atlas: &mut LcdGlyphAtlas,
    tr: &mut crate::gpu::LcdTextRendererInstanced,
    mode: LcdMode,
) {
    const W: u32 = 256;
    const H: u32 = 4;
    // SAFETY: the current pbuffer covers the viewport. The disposable atlas
    // has room for the masks and all rows have four-byte aligned lengths.
    unsafe {
        // A thin horizontal stroke split across two rows can leave each
        // texel at ~37% coverage (e.g. 警). Check actual sRGB output and
        // keep the same transfer function across zoom levels.
        let ramp = crate::font::lcd_atlas::GlyphInfo {
            atlas: [8, 0, 512, 2],
            width: 256,
            height: 1,
            ..Default::default()
        };
        let mask: Vec<u8> = (0..=255).collect();
        gl.viewport(0, 0, W as i32, H as i32);
        gl.clear_color(1., 1., 1., 1.);
        let mut reference = None;
        gl.disable(glow::DITHER);
        for size in [16., 12., 14., 15., 20., 16.] {
            atlas.resize(size);
            atlas.upload_if_dirty(gl);
            atlas.upload_test_strip(gl, 4, &mask);
            gl.clear(glow::COLOR_BUFFER_BIT);
            tr.begin();
            tr.push_glyph_scaled(
                &ramp,
                0.,
                0.,
                256.,
                1.,
                [0., 0., 0., 1.],
                [1.; 3],
                0.75,
                atlas,
            );
            tr.flush(gl, atlas, W, H);
            let mut strip = [0; 256 * 4];
            gl.read_pixels(
                0,
                H as i32 - 1,
                256,
                1,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut strip),
            );
            assert_eq!(gl.get_error(), glow::NO_ERROR);
            let levels: Vec<_> = strip.chunks_exact(4).map(|pixel| pixel[0]).collect();
            assert_eq!((levels[0], levels[255]), (255, 0));
            assert!(levels.windows(2).all(|pair| pair[0] >= pair[1]));
            assert!(
                (130..=175).contains(&levels[96]),
                "thin stroke at {size}px: {}",
                levels[96]
            );
            assert_eq!(&levels, reference.get_or_insert_with(|| levels.clone()));
        }
        // Reuse a linked program, change tone, then restore it. The final
        // frame must match the original ramp byte for byte.
        for changed in [true, true, false] {
            tr.set_gamma(if changed {
                2.0
            } else {
                crate::constants::LCD_DEFAULT_GAMMA
            });
            gl.clear(glow::COLOR_BUFFER_BIT);
            tr.flush(gl, atlas, W, H);
            let mut strip = [0; 256 * 4];
            gl.read_pixels(
                0,
                H as i32 - 1,
                256,
                1,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut strip),
            );
            let levels = strip.chunks_exact(4).map(|p| p[0]);
            assert_eq!(
                levels.eq(reference.as_ref().unwrap().iter().copied()),
                !changed
            );
        }
        if mode == LcdMode::Grayscale {
            let levels = reference.unwrap();
            let error = levels
                .iter()
                .enumerate()
                .map(|(i, &value)| {
                    let c = (1.15 * (i as f64 / 255.).powf(1.15) - 0.075).clamp(0., 1.);
                    let l = 1. - (c + c * (1. - c) * (2.4 - 1.65 * c));
                    let srgb = if l <= 0.0031308 {
                        12.92 * l
                    } else {
                        1.055 * l.powf(1. / 2.4) - 0.055
                    };
                    value.abs_diff((255. * srgb).round() as u8)
                })
                .max()
                .unwrap();
            eprintln!(
                "R8 95={} 96={} 128={} max reference error={error}",
                levels[95], levels[96], levels[128]
            );
            assert!(error <= 2);

            // Compare the same 256 edge coverages in both polarities.
            // Keep the selector through a cell split and a width fit.
            let mut contrast = |curve_tone: bool, reverse: bool, shade: u8| {
                let glyph = crate::font::lcd_atlas::GlyphInfo { curve_tone, ..ramp };
                let dark = f32::from(shade) / 255.;
                let (fg, bg) = if reverse { (dark, 1.) } else { (1., dark) };
                gl.clear_color(bg, bg, bg, 1.);
                gl.clear(glow::COLOR_BUFFER_BIT);
                tr.begin();
                tr.push_glyph_with_info(&glyph, 0., 0., [fg, fg, fg, 1.], [bg; 3], 0.);
                // Change red by one code value to force two quads while
                // keeping the measured green channel's endpoints fixed.
                tr.split_cell_glyph(0, 0., 128., 2, 2, |col| {
                    ([bg - col as f32 / 255., bg, bg], col as f32)
                });
                assert_eq!(tr.instance_count(), 2);
                tr.fit_text_width(0, 0., 256.);
                tr.flush(gl, atlas, W, H);
                let mut strip = [0; 256 * 4];
                gl.read_pixels(0, H as i32 - 1, 256, 1, glow::RGBA, glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(&mut strip));
                strip.chunks_exact(4).map(|p| p[1].abs_diff((bg * 255.).round() as u8))
                    .collect::<Vec<_>>()
            };
            let light = contrast(true, false, 44);
            let dark = contrast(true, true, 44);
            assert_eq!(light, contrast(false, false, 44));
            assert_eq!((dark[0], dark[255]), (0, 211));
            assert!(dark.windows(2).all(|p| p[0] <= p[1]));
            assert!(dark.iter().zip(&light).all(|(a, b)| a.abs_diff(*b) <= 3));
            // Darkening the foreground should preserve the fraction of
            // available contrast at each point of the coverage ramp.
            for shade in [0, 10, 22, 33] {
                let ramp = contrast(true, true, shade);
                let span = 255 - shade;
                assert_eq!((ramp[0], ramp[255]), (0, span));
                assert!(ramp.windows(2).all(|p| p[0] <= p[1]));
                for (i, (&value, &reference)) in ramp.iter().zip(&dark).enumerate() {
                    let expected = (f32::from(reference) * f32::from(span) / 211.).round() as u8;
                    assert!(value.abs_diff(expected) <= 4, "{shade} at {i}: {value} vs {expected}");
                }
            }
            // Colored edges should track the ink's hue while retaining
            // the original linear luminance and monotone RGB ramps.
            gl.clear_color(1., 1., 1., 1.);
            let luminance = |rgb: [f32; 3]| {
                let [r, g, b] = rgb.map(crate::cell_ink::srgb_to_linear);
                0.2126 * r + 0.7152 * g + 0.0722 * b
            };
            let mut strip = [0u8; 256 * 4];
            for rgb in [[194u8, 38, 56], [12, 87, 205], [1, 114, 56], [255, 0, 0]] {
                let fg = rgb.map(|c| f32::from(c) / 255.);
                let ink = 1. - luminance(fg);
                gl.clear(glow::COLOR_BUFFER_BIT);
                tr.begin();
                tr.push_glyph_with_info(&ramp, 0., 0., [fg[0], fg[1], fg[2], 1.], [1.; 3], 0.);
                tr.flush(gl, atlas, W, H);
                gl.read_pixels(0, H as i32 - 1, 256, 1, glow::RGBA, glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(&mut strip));
                let mut last = [255u8; 3];
                for (i, px) in strip.chunks_exact(4).enumerate() {
                    let color = [px[0], px[1], px[2]];
                    let c = (1.15 * (i as f32 / 255.).powf(1.15) - 0.075).clamp(0., 1.);
                    let expected = 1. - ink * (c + ink * c * (1. - c) * (2.4 - 1.65 * c));
                    let actual = luminance(color.map(|v| f32::from(v) / 255.));
                    assert!((actual - expected).abs() < 0.01, "{rgb:?} at {i}: {actual} vs {expected}");
                    assert!((0..3).all(|j| color[j] <= last[j]), "{rgb:?} at {i}");
                    if i == 128 && rgb == [194, 38, 56] {
                        // A single scalar correction leaves a pink edge.
                        assert!(color[0] > color[1].saturating_add(85), "{color:?}");
                    }
                    last = color;
                }
                assert!((0..3).all(|j| last[j].abs_diff(rgb[j]) <= 1));
            }
            // Crossing the background value in just one color channel
            // should never cause a jump in the neighboring channels.
            let mut previous = None::<[u8; 4]>;
            for blue in 249..=251 {
                let bg = 250. / 255.;
                gl.clear_color(bg, bg, bg, 1.);
                gl.clear(glow::COLOR_BUFFER_BIT);
                tr.begin();
                tr.push_glyph_with_info(&ramp, 0., 0.,
                    [165. / 255., 0., blue as f32 / 255., 1.], [bg; 3], 0.);
                tr.flush(gl, atlas, W, H);
                let mut px = [0; 4];
                gl.read_pixels(128, H as i32 - 1, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(&mut px));
                if let Some(old) = previous {
                    assert!((0..4).all(|i| old[i].abs_diff(px[i]) <= 2), "{old:?} to {px:?}");
                }
                previous = Some(px);
            }
            gl.clear_color(1., 1., 1., 1.);


            // Zero borders isolate a single sample and a two-row stroke.
            let mask = [
                0, 0, 0, 0, 0, 0, 0, 0, 0, 95, 0, 0, 95, 95, 95, 0, 0, 0, 0, 0, 95, 95, 95, 0, 0,
                0, 0, 0, 0, 0, 0, 0,
            ];
            atlas.bind(gl, 0);
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                4,
                0,
                8,
                4,
                glow::RED,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(&mask),
            );
            let glyph = crate::font::lcd_atlas::GlyphInfo {
                atlas: [8, 0, 16, 8],
                width: 8,
                height: 4,
                ..Default::default()
            };
            gl.clear(glow::COLOR_BUFFER_BIT);
            tr.begin();
            tr.push_glyph_scaled(&glyph, 0., 0., 8., 4., [0., 0., 0., 1.], [1.; 3], 0., atlas);
            tr.flush(gl, atlas, W, H);
            let mut pixels = [0; 8 * 4 * 4];
            gl.read_pixels(
                0,
                H as i32 - 4,
                8,
                4,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(&mut pixels),
            );
            assert_eq!(gl.get_error(), glow::NO_ERROR);
            for (i, pixel) in pixels.chunks_exact(4).enumerate() {
                let a = mask[(3 - i / 8) * 8 + i % 8];
                assert_eq!(pixel[..3], [levels[a as usize]; 3]);
            }
        }
        gl.enable(glow::DITHER);
    }
}

// Save the actual GLES framebuffer at native resolution, outside timed frames.
fn capture_text(
    gl: &glow::Context,
    path: &std::path::Path,
    mode: LcdMode,
    review: Option<u32>,
) -> anyhow::Result<()> {
    use crate::font::{
        fontconfig::FontMatch,
        freetype::{FaceSource, FtFont},
    };
    let lines: &[&str] = if review.is_some() {
        &[
            "編集 警告 認識 機能 構築 漢字 読書 資料 繊細 ぬ め 目 日 量 鬱",
            "東京駅の乗換案内を検索。設定を確認してから、次へ進みます。",
            "let file_01 = (width + 1) / 2;   // 境界と余白を確認",
            "Il1| 0O8B rn m w i @# {} [] () -> => !== === gypqj .,:; /",
        ]
    } else {
        &["Rust 1Il|  abc 日本語の細い線 永国書警鬱 「東京」。"]
    };
    let sizes: &[u32] = if let Some(size) = review.as_ref() {
        std::slice::from_ref(size)
    } else {
        &[12, 16, 20]
    };
    let w = if review.is_some() { 800 } else { 720 };
    let h = (sizes.len() * lines.len() * 120) as u32;
    let mut tr = crate::gpu::LcdTextRendererInstanced::new(gl, mode)?;
    // SAFETY: the current bench pbuffer covers this viewport and readback.
    unsafe {
        gl.viewport(0, 0, w as i32, h as i32);
        gl.clear_color(1., 1., 1., 1.);
        gl.clear(glow::COLOR_BUFFER_BIT);
    }
    for (i, size) in sizes.iter().copied().enumerate() {
        let load = |file: &str| {
            FtFont::load(
                FaceSource::File(FontMatch {
                    path: file.into(),
                    family: String::new(),
                    index: 0,
                }),
                size,
                mode,
                LcdFilterMode::Default,
                None,
                HintingMode::Light,
            )
        };
        let main = load("work/qemu/mono.ttf")?;
        let cjk = load("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc")?;
        let mut atlas = LcdGlyphAtlas::new(
            gl,
            main,
            size,
            None,
            Some(cjk),
            mode,
            LcdFilterMode::Default,
            None,
            true,
            HintingMode::Light,
        )?;
        eprintln!(
            "{} {mode:?} {size}px cell={}x{}",
            path.display(),
            atlas.cell_width,
            atlas.cell_height
        );
        for ch in lines.iter().flat_map(|line| line.chars()) {
            atlas.ensure_glyph(ch);
        }
        atlas.upload_if_dirty(gl);
        tr.begin();
        for (row, (fg, bg, mix)) in [
            ([0.; 3], [1.; 3], 0.75),
            ([0.12, 0.16, 0.24], [0.94, 0.96, 0.98], 0.75),
            ([1.; 3], [0.; 3], 0.),
            ([0.93, 0.95, 1.], [0.16, 0.18, 0.24], 0.),
        ]
        .into_iter()
        .enumerate()
        {
            for (j, sample) in lines.iter().enumerate() {
                let y = (((i * 4 + row) * lines.len() + j) * 30) as f32;
                tr.set_bg_color(bg[0], bg[1], bg[2]);
                tr.push_rect(0., y, w as f32, 30., [bg[0], bg[1], bg[2], 1.], &atlas);
                tr.push_rect(5., y + 7., 4., 16., [fg[0], fg[1], fg[2], 1.], &atlas);
                let mut x = 16.;
                for ch in sample.chars() {
                    tr.push_char_with_bg(
                        ch,
                        x,
                        y + 21.,
                        [fg[0], fg[1], fg[2], 1.],
                        bg,
                        mix,
                        &atlas,
                    );
                    x += atlas.cell_width * if ch.is_ascii() { 1. } else { 2. };
                }
                assert!(x <= w as f32);
            }
        }
        tr.flush(gl, &atlas, w, h);
        atlas.destroy(gl);
    }
    let mut pixels = vec![0; (w * h * 4) as usize];
    // SAFETY: RGBA8 storage matches the viewport and pack alignment.
    unsafe {
        gl.read_pixels(
            0,
            0,
            w as i32,
            h as i32,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(&mut pixels),
        );
        assert_eq!(gl.get_error(), glow::NO_ERROR);
    }
    tr.destroy(gl);
    let mut image = image::RgbaImage::from_raw(w, h, pixels).unwrap();
    image::imageops::flip_vertical_in_place(&mut image);
    image::DynamicImage::ImageRgba8(image)
        .to_rgb8()
        .save(path)?;
    Ok(())
}

// Isolate a single fixed-pitch ASCII row. Replay the entire row under a
// scissor so neighboring glyphs can still contribute to the changed area.
fn check_column_damage(
    gl: &glow::Context,
    tr: &mut crate::gpu::LcdTextRendererInstanced,
    atlas: &LcdGlyphAtlas,
    target: &crate::gpu::Fbo,
) -> anyhow::Result<()> {
    let (w, h) = target.size();
    let cell = atlas.cell_width;
    let cols = (w as f32 / cell) as usize;
    let height = (atlas.cell_height.ceil() as u32 + 8).min(h);
    let frames: Vec<_> = [(0, "1%"), (0, "100%"), (0, "9%"), (5, "9%"), (5, "")]
        .into_iter().map(|(offset, field)| {
            let mut row = "ABC ".repeat(cols / 4);
            let mid = row.len() / 2;
            row.replace_range(mid..mid + 8, "        ");
            row.replace_range(mid + offset..mid + offset + field.len(), field);
            row
        }).collect();
    let mut reference = Vec::new();
    let mut overlay = image::RgbImage::new(w, height * frames.len() as u32);
    for mode in ["full", "row", "columns"] {
        target.clear(gl, 0., 0., 0., 1.);
        let mut samples = Vec::new();
        let mut previous = "";
        for i in 0..220 {
            let index = i % frames.len();
            let row = &frames[index];
            let start = Instant::now();
            let (left, right) = if mode == "columns" && previous.len() == row.len() {
                let mut diff = previous.bytes().zip(row.bytes()).enumerate()
                    .filter_map(|(i, (a, b))| (a != b).then_some(i));
                let first = diff.next().expect("every frame must change");
                let last = diff.next_back().unwrap_or(first);
                // Allow one neighboring cell for LCD filtering and overhang.
                ((first.saturating_sub(1) as f32 * cell).floor() as u32,
                 ((last + 2) as f32 * cell).ceil().min(w as f32) as u32)
            } else { (0, w) };
            let rows = if mode == "full" { h } else { height };
            // SAFETY: render_text keeps the context current. Readback covers
            // the entire RGBA8 target and is excluded from timings.
            unsafe {
                gl.enable(glow::SCISSOR_TEST);
                gl.scissor(left as i32, (h - rows) as i32, (right - left) as i32, rows as i32);
                gl.clear_color(0., 0., 0., 1.);
                gl.clear(glow::COLOR_BUFFER_BIT);
                tr.begin();
                tr.push_text(row, 0., atlas.ascent + 4., [1.; 4], atlas);
                tr.flush(gl, atlas, w, h);
                gl.disable(glow::SCISSOR_TEST);
                gl.finish();
                if i >= 20 { samples.push(start.elapsed()); }
                if i < frames.len() {
                    let mut data = vec![0; (w * h * 4) as usize];
                    gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE,
                        glow::PixelPackData::Slice(&mut data));
                    assert_eq!(gl.get_error(), glow::NO_ERROR);
                    if mode == "full" {
                        assert!(data.chunks_exact(4).any(|p| p[0] != 0));
                        reference.push(data);
                    } else {
                        assert!(reference[index] == data, "damage mismatch {mode} frame {i}");
                        if mode == "columns" {
                            for y in 0..height {
                                for x in 0..w {
                                    let p = (((h - 1 - y) * w + x) * 4) as usize;
                                    let mut rgb = image::Rgb([data[p], data[p + 1], data[p + 2]]);
                                    if (left..right).contains(&x) {
                                        rgb[1] = rgb[1].saturating_add(65);
                                        rgb[2] = rgb[2].saturating_add(85);
                                    }
                                    overlay.put_pixel(x, i as u32 * height + y, rgb);
                                }
                            }
                        }
                    }
                }
            }
            previous = row;
        }
        assert_eq!(samples.len(), 200);
        samples.sort();
        eprintln!("damage {mode} p50 {:?} p95 {:?}", samples[samples.len()/2], samples[samples.len()*95/100]);
    }
    if let Some(path) = std::env::var_os("BCON_TEST_DAMAGE_PNG") {
        overlay.save(path)?;
    }
    Ok(())
}

// Compare a single bounding upload with separate edits through the real
// texture cache. Finish each draw before timing the next one.
fn check_image_edits(gl: &glow::Context, width: u32, height: u32) -> anyhow::Result<()> {
    use crate::terminal::{Terminal, TerminalImage};
    let mut term = Terminal::for_test(80, 40);
    let mut renderer = crate::gpu::ImageRenderer::new(gl)?;
    let id = 42;
    let pixels = [15, 30, 55, 255].repeat((width * height) as usize);
    term.images.insert(TerminalImage::new(id, width, height, pixels));
    let draw = |renderer: &mut crate::gpu::ImageRenderer, term: &Terminal| {
        renderer.sync_textures(gl, |_, _| Some(true));
        renderer.begin();
        renderer.draw_uv(crate::gpu::image_key(1, id), [0., 0., width as f32, height as f32],
            (0., 0., 1., 1.), None);
        renderer.flush(gl, width, height, &term.images);
        // SAFETY: the benchmark owns the current GLES context.
        unsafe { gl.finish(); }
    };
    draw(&mut renderer, &term);
    let mut actual = vec![0; (width * height * 4) as usize];
    for (w, h) in [(132, 40), (256, 128), (512, 384), (width, height)] {
        let a = [0, 0, 64, 40];
        let b = [w - 64, h - 40, 64, 40];
        let mut samples = [Vec::new(), Vec::new()];
        for (pass, pair) in [false, true, true, false].into_iter().enumerate() {
            for i in 0..32 {
                let tone = (pass * 32 + i) as u8;
                term.bench_edit(id, a, [tone, 80, 120, 255], pair.then_some(a));
                term.bench_edit(id, b, [190, tone, 40, 255], Some(if pair { b } else { [0, 0, w, h] }));
                let start = Instant::now();
                draw(&mut renderer, &term);
                if i >= 4 { samples[pair as usize].push(start.elapsed()); }
            }
            // SAFETY: a full RGBA8 readback fits in actual.
            unsafe {
                assert_eq!(gl.get_parameter_i32(glow::UNPACK_ROW_LENGTH), 0);
                gl.read_pixels(0, 0, width as i32, height as i32, glow::RGBA,
                    glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(&mut actual));
                assert_eq!(gl.get_error(), glow::NO_ERROR);
            }
            let row = width as usize * 4;
            let expected = term.images.get(id).unwrap().current_frame_data();
            assert!(actual.chunks_exact(row).rev().eq(expected.chunks_exact(row)),
                    "image edits differ at {w}x{h} pass {pass}");
        }
        for (label, mut times) in ["bounds", "adaptive"].into_iter().zip(samples) {
            times.sort_unstable();
            eprintln!("edits {w}x{h} {label} p50 {:?} p95 {:?}", times[times.len() / 2], times[times.len() * 95 / 100]);
        }
    }
    renderer.destroy(gl);
    Ok(())
}

// Simulate a reused output buffer. Draw each pointer over the retained
// background, then check every pixel after restoring its previous bounds.
fn check_pointer_restore(gl: &glow::Context, buffer: &crate::gpu::Fbo, w: u32, h: u32) {
    use crate::gpu::fbo::BlitHistory;
    use crate::terminal::pointer_shape::PointerShape;
    let mut pixels = vec![0; (w * h * 4) as usize];
    let mut history = BlitHistory::default();
    let mut samples = [Vec::new(), Vec::new()];
    let (width, height) = (w as i32, h as i32);
    buffer.clear(gl, 0., 1., 0., 1.);
    buffer.blit_to_screen(gl, w, h, None);
    // SAFETY: the benchmark owns a current context with a w by h RGBA target.
    unsafe {
        for partial in [false, true, true, false] {
            for i in 0..40 {
                let shape = PointerShape::ALL[i % PointerShape::ALL.len()];
                let (x, y) = match i / 5 {
                    0 => (0, 0),
                    1 => (width - 1, height - 1),
                    _ => (width / 2, height / 2),
                };
                history.record(1, 0, 0, Some(shape.bounds(x, y)));
                gl.enable(glow::SCISSOR_TEST);
                gl.clear_color(1., 0., 0., 1.);
                shape.draw(|dx, dy, pw, ph, _| {
                    gl.scissor(x + dx, height - y - dy - ph, pw, ph);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                });
                gl.disable(glow::SCISSOR_TEST);
                gl.finish();
                let damage = history.record(1, 0, 0, None).unwrap();
                let start = Instant::now();
                buffer.blit_to_screen(gl, w, h, partial.then_some((damage, 8., 20.)));
                gl.finish();
                if i < 10 || i == 39 {
                    gl.read_pixels(0, 0, width, height, glow::RGBA, glow::UNSIGNED_BYTE,
                        glow::PixelPackData::Slice(&mut pixels));
                    assert!(pixels.chunks_exact(4).all(|p| p == [0, 255, 0, 255]));
                } else {
                    samples[partial as usize].push(start.elapsed());
                }
            }
        }
        assert_eq!(gl.get_error(), glow::NO_ERROR);
    }
    for (label, mut times) in ["full", "bounds"].into_iter().zip(samples) {
        times.sort_unstable();
        eprintln!("pointer restore {label} p50 {:?} p95 {:?}", times[times.len()/2], times[times.len()*95/100]);
    }
}

/// Lines and blocks are drawn without a font glyph, so nothing else has put
/// them in the atlas. They must still show under a block cursor.
fn check_block_cursor(tr: &mut crate::gpu::LcdTextRendererInstanced, atlas: &mut LcdGlyphAtlas) {
    let mut term = crate::terminal::Terminal::for_test(12, 2);
    term.process_output("a─│╭█▌░\u{e0b0}".as_bytes());
    let mut missing = Vec::new();
    for cursor in 0..8 {
        tr.begin();
        crate::cell_ink::draw_block_text(tr, atlas, &term.grid, None, None, crate::cell_ink::BlockText {
            row: 0, cursor, x: cursor as f32 * atlas.cell_width, y: 0.,
            baseline: atlas.ascent.round(), width: atlas.cell_width,
            fg: [1.; 4], bg: [0.; 3], blink_visible: true,
        });
        // Neighbors are replayed too. Isolate the glyph of the cursor cell.
        let all = tr.instance_count();
        let mut blank = crate::terminal::Terminal::for_test(12, 2);
        let text: String = (0..8).map(|c| if c == cursor { ' ' } else {
            term.grid.cell(0, c).ch() }).collect();
        blank.process_output(text.as_bytes());
        tr.begin();
        crate::cell_ink::draw_block_text(tr, atlas, &blank.grid, None, None, crate::cell_ink::BlockText {
            row: 0, cursor, x: cursor as f32 * atlas.cell_width, y: 0.,
            baseline: atlas.ascent.round(), width: atlas.cell_width,
            fg: [1.; 4], bg: [0.; 3], blink_visible: true,
        });
        if all <= tr.instance_count() { missing.push(term.grid.cell(0, cursor).ch()); }
    }
    tr.begin();
    assert!(missing.is_empty(), "invisible under the cursor: {missing:?}");
}

#[cfg(test)]
pub(crate) fn with_gl(f: impl FnOnce(&glow::Context) + Send + 'static) {
    let _shared = DISPLAY_USE.read().unwrap_or_else(|e| e.into_inner());
    let egl = bench_egl();
    std::thread::spawn(move || {
        let _current = bench_context(egl, 256, 256).unwrap();
        // SAFETY: the context stays current on this thread for the closure.
        let gl = unsafe { glow::Context::from_loader_function(|n| egl.get_proc_address(n).map_or(std::ptr::null(), |f| f as *const _)) };
        unsafe { gl.viewport(0, 0, 256, 256); }
        f(&gl);
    }).join().unwrap();
}

#[cfg(test)]
fn read(gl: &glow::Context) -> Vec<u8> {
    let mut p = vec![0; 256 * 256 * 4];
    unsafe { gl.read_pixels(0, 0, 256, 256, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(&mut p)); }
    p.chunks_exact(1024).rev().flatten().copied().collect()
}

#[cfg(test)]
pub(crate) fn test_atlas(gl: &glow::Context, size: u32) -> LcdGlyphAtlas {
    test_atlas_mode(gl, size, LcdMode::Grayscale)
}

#[cfg(test)]
pub(crate) fn test_atlas_mode(gl: &glow::Context, size: u32, mode: LcdMode) -> LcdGlyphAtlas {
    let face = crate::font::fontconfig::FontFinder::new().unwrap().find_font("DejaVu Sans Mono").unwrap();
    let font = crate::font::FtFont::load(crate::font::freetype::FaceSource::File(face), size,
        mode, LcdFilterMode::Default, None, HintingMode::Light).unwrap();
    LcdGlyphAtlas::new(gl, font, size, None, None, mode, LcdFilterMode::Default,
        None, false, HintingMode::Light).unwrap()
}

#[test]
#[ignore = "requires Mesa surfaceless EGL and DejaVu Sans Mono"]
fn cursor_next_to_an_accent_rebuilds_the_cluster_on_a_cache_miss() {
    with_gl(|gl| {
        let mut atlas = test_atlas(gl, 16);
        let data = crate::font::resolve_font("DejaVu Sans Mono").unwrap();
        let mut text = crate::gpu::LcdTextRendererInstanced::new(gl, LcdMode::Grayscale).unwrap();
        let mut term = crate::terminal::Terminal::for_test(4, 1);
        term.process_output("\x1b[1mя\u{301}\x1b[0m.".as_bytes());
        let (w, h, baseline) = (atlas.cell_width, atlas.cell_height, atlas.ascent);
        text.begin();
        text.push_rect(0., 0., 256., 256., [0., 0., 0., 1.], &atlas);
        crate::cell_ink::draw_block_text(&mut text, &mut atlas, &term.grid, None, Some(&data), crate::cell_ink::BlockText {
            row: 0, cursor: 1, x: w, y: 0., baseline, width: w,
            fg: [1.; 4], bg: [0.; 3], blink_visible: true,
        });
        atlas.upload_if_dirty(gl);
        text.flush(gl, &atlas, 256, 256);
        let pixels = read(gl);
        // The period under the cursor leaves the upper half empty.
        let ink = |col| pixels.chunks_exact(1024).take(h as usize / 2).any(|row| {
            let start = col * w as usize * 4;
            row[start..start + w as usize * 4].chunks_exact(4).any(|p| p[0] > 8)
        });
        assert_eq!(text.instance_count(), 4);
        assert!(ink(0) && !ink(1));
        text.destroy(gl);
        atlas.destroy(gl);
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL"]
fn scroll_copy_clears_old_margins() {
    with_gl(|gl| {
        let frame = crate::gpu::Fbo::new(gl, 256, 256).unwrap();
        let spare = frame.spare(gl).unwrap();
        frame.clear(gl, 0., 1., 0., 1.);
        // Ink of an older frame, for example with another font size.
        spare.clear(gl, 1., 1., 1., 1.);
        spare.copy_rows(gl, &frame, (0, 8, 256, 200), 20, Some((0., 0., 1.)));
        let pixels = read(gl);
        for (y, row) in pixels.chunks_exact(1024).enumerate() {
            let want = match y {
                8..188 => [0, 255, 0, 255],
                // The caller draws the exposed rows.
                188..208 => [255; 4],
                _ => [0, 0, 255, 255],
            };
            assert!(row.chunks_exact(4).all(|p| p == want), "row {y}: {:?}", &row[..4]);
        }
        frame.destroy(gl);
        spare.destroy(gl);
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL"]
fn copied_rows_stay_inside_their_pane() {
    with_gl(|gl| {
        let frame = crate::gpu::Fbo::new(gl, 256, 256).unwrap();
        let spare = frame.spare(gl).unwrap();
        // Every pixel row has its own shade.
        frame.bind(gl);
        frame.clear_regions(gl, [(0., 0., 256., 256.)], 0, (0., 0., 0.));
        for y in 0..256 {
            frame.clear_regions(gl, [(0., y as f32, 256., 1.)], 0, (y as f32 / 255., 0., 0.));
        }
        for shift in [7, -7, 60, -60] {
            spare.clear(gl, 0., 1., 0., 1.);
            spare.copy_rows(gl, &frame, (40, 16, 100, 128), shift, None);
            for (y, row) in read(gl).chunks_exact(1024).enumerate() {
                for (x, pixel) in row.chunks_exact(4).enumerate() {
                    let from = y as i32 + shift;
                    let inside = (40..140).contains(&x) && (16..144).contains(&y);
                    let want = if inside && (16..144).contains(&from) { from } else { y as i32 };
                    assert_eq!(pixel, [want as u8, 0, 0, 255], "{x},{y} shift {shift}");
                }
            }
        }
        frame.destroy(gl);
        spare.destroy(gl);
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL"]
fn small_previews_include_every_line_of_a_large_image() {
    with_gl(|gl| for (scale, line) in [(8, 7), (12, 5), (16, 0), (16, 8)] {
        let size = 64 * scale;
        let pixels = (0..size * size).flat_map(|i| [[0, 0, 0, 255], [255; 4]][(i % size % scale == line) as usize]).collect();
        let mut term = crate::terminal::Terminal::for_test(8, 4);
        term.images.insert(crate::terminal::TerminalImage::new(1, size, size, pixels));
        let mut renderer = crate::gpu::ImageRenderer::new(gl).unwrap();
        let mut draw = || {
            renderer.sync_textures(gl, |_, _| Some(true));
            renderer.begin();
            renderer.draw_uv(crate::gpu::image_key(1, 1), [0., 0., 64., 64.], (0., 0., 1., 1.), None);
            renderer.flush(gl, 256, 256, &term.images);
            unsafe { gl.finish(); }
        };
        draw();
        let start = Instant::now();
        for _ in 0..8 { draw(); }
        eprintln!("1/{scale} {size}x{size} {:?}", start.elapsed() / 8);
        let gray = 255. / scale as f32;
        let shown = read(gl);
        for p in (0..64).flat_map(|y| (0..64).map(move |x| (y * 256 + x) * 4)) {
            assert!((shown[p] as f32 - gray).abs() < gray * 0.2 + 1., "1/{scale}, line {line}: {} instead of {gray}", shown[p]);
        }
        renderer.destroy(gl);
    });
}

// Equal-sized uploads of one frame must not replace each other, as text
// rows did on virgl. Each batch owns one row of the image.
#[test]
#[ignore = "requires Mesa surfaceless EGL"]
fn batches_of_one_frame_keep_their_own_quads() {
    with_gl(|gl| {
        unsafe { eprintln!("{}", gl.get_parameter_string(glow::RENDERER)); }
        let mut ui = crate::gpu::UiRenderer::new(gl).unwrap();
        let mut curly = crate::gpu::CurlyRenderer::new(gl).unwrap();
        let mut images = crate::gpu::ImageRenderer::new(gl).unwrap();
        let mut term = crate::terminal::Terminal::for_test(8, 4);
        for (id, color) in [(1, [255, 0, 0, 255]), (2, [0, 255, 0, 255])] {
            term.images.insert(crate::terminal::TerminalImage::new(id, 4, 4, color.repeat(16)));
        }
        let color = |row: usize| if row % 2 == 0 { [1., 0., 0., 1.] } else { [0., 1., 0., 1.] };
        for frame in 0..20 {
            for kind in ["ui", "curly", "image"] {
                unsafe { gl.clear_color(0., 0., 0., 1.); gl.clear(glow::COLOR_BUFFER_BIT); }
                images.sync_textures(gl, |_, _| Some(true));
                images.begin();
                for row in 0..64 {
                    let y = row as f32 * 4.;
                    match kind {
                        "ui" => { ui.begin(); ui.push_rounded_rect(0., y, 256., 4., 0., color(row)); ui.flush(gl, 256, 256); }
                        "curly" => {
                            curly.begin();
                            curly.push_curly(0., y, 256., 4., color(row), 0., 8., 8., y + 2., (0., 256.));
                            curly.flush(gl, 256, 256);
                        }
                        _ => images.draw_uv(crate::gpu::image_key(1, 1 + row as u32 % 2), [0., y, 256., 4.], (0., 0., 1., 1.), None),
                    }
                }
                if kind == "image" { images.flush(gl, 256, 256, &term.images); }
                let shown = read(gl);
                for row in 0..64 {
                    let p = (row * 4 + 2) * 1024 + 512;
                    let expected = if row % 2 == 0 { [255, 0, 0] } else { [0, 255, 0] };
                    assert_eq!(shown[p..p + 3], expected, "{kind} row {row}, frame {frame}");
                }
            }
        }
        images.destroy(gl);
        curly.destroy(gl);
        ui.destroy(gl);
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL"]
fn transparent_layers_keep_full_alpha_under_translucent_shapes() {
    with_gl(|gl| {
        let layer = crate::gpu::Fbo::new(gl, 256, 256).unwrap();
        layer.bind(gl);
        let mut ui = crate::gpu::UiRenderer::new(gl).unwrap();
        let mut images = crate::gpu::ImageRenderer::new(gl).unwrap();
        let mut term = crate::terminal::Terminal::for_test(8, 4);
        term.images.insert(crate::terminal::TerminalImage::new(1, 4, 4, [255, 255, 255, 128].repeat(16)));
        for image in [false, true] {
            // The left half of the layer is opaque, the right half shows the video below.
            unsafe {
                gl.clear_color(0., 0., 0., 0.); gl.clear(glow::COLOR_BUFFER_BIT);
                gl.enable(glow::SCISSOR_TEST); gl.scissor(0, 0, 128, 256);
                gl.clear_color(0., 0., 0., 1.); gl.clear(glow::COLOR_BUFFER_BIT);
                gl.disable(glow::SCISSOR_TEST);
            }
            if image {
                images.sync_textures(gl, |_, _| Some(true));
                images.begin();
                images.draw_uv(crate::gpu::image_key(1, 1), [0., 0., 256., 256.], (0., 0., 1., 1.), None);
                images.flush(gl, 256, 256, &term.images);
            } else {
                ui.begin();
                ui.push_rounded_rect(0., 0., 256., 256., 0., [1., 1., 1., 0.5]);
                ui.flush(gl, 256, 256);
            }
            let shown = read(gl);
            let alpha = [64, 192].map(|x| shown[(128 * 256 + x) * 4 + 3]);
            assert_eq!(alpha[0], 255, "image={image}");
            assert!(alpha[1].abs_diff(128) <= 1, "image={image}: {}", alpha[1]);
        }
        layer.destroy(gl);
        images.destroy(gl);
        ui.destroy(gl);
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL"]
fn emoji_edges_do_not_darken() {
    use crate::font::emoji::{EmojiAtlas, EmojiGlyph};
    with_gl(|gl| {
        {
            let rgb = [255u8; 3];
            // Premultiplied anti-aliased disc, as decoded from a PNG.
            let mut data = Vec::new();
            for y in 0..128 { for x in 0..128 {
                let d = ((x as f32 - 63.5).powi(2) + (y as f32 - 63.5).powi(2)).sqrt();
                let a = (60.5 - d).clamp(0., 1.);
                data.extend(rgb.map(|c| (c as f32 * a) as u8)); data.push((a * 255.) as u8);
            } }
            let mut emoji = EmojiAtlas::new(None);
            let info = emoji.add_glyph(1, EmojiGlyph { width: 128, height: 128, data }, 20).unwrap();
            emoji.upload_if_dirty(gl);
            let mut r = crate::gpu::EmojiRenderer::new(gl).unwrap();
            r.begin();
            r.push_emoji(10., 10., 20., 20., info.uv_x, info.uv_y, info.uv_w, info.uv_h);
            // Background of the same color: a clean edge is invisible.
            unsafe { let c = rgb.map(|c| c as f32 / 255.); gl.clear_color(c[0], c[1], c[2], 1.); gl.clear(glow::COLOR_BUFFER_BIT); }
            r.flush(gl, &emoji, 256, 256);
            let p = read(gl);
            let worst = p.chunks_exact(4).map(|q| (0..3).map(|i| rgb[i].abs_diff(q[i])).max().unwrap()).max().unwrap();
            assert!(worst <= 2, "edge differs from its own color by {worst}");
        }
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL and DejaVu Sans Mono"]
fn translucent_rectangles_blend_in_submission_order() {
    with_gl(|gl| {
        let mut atlas = test_atlas(gl, 16);
        let mut text = crate::gpu::LcdTextRendererInstanced::new(gl, LcdMode::Grayscale).unwrap();
        text.set_contrast(0.5);
        text.begin();
        text.push_rect(0., 0., 32., 32., [0., 1., 0., 1.], &atlas);
        text.push_rect(0., 0., 16., 32., [1., 0., 0., 0.5], &atlas);
        text.push_rect(0., 0., 8., 32., [0., 0., 1., 1.], &atlas);
        atlas.upload_if_dirty(gl);
        text.flush(gl, &atlas, 256, 256);
        let pixels = read(gl);
        assert_eq!(pixels[..4], [0, 0, 255, 255]);
        let middle = &pixels[48..52];
        assert!(middle[0].abs_diff(128) <= 1 && middle[1].abs_diff(128) <= 1, "{middle:?}");
        assert_eq!(middle[2..], [0, 255]);
        assert_eq!(pixels[96..100], [0, 255, 0, 255]);
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL and DejaVu Sans Mono"]
fn undercurl_survives_cell_backgrounds_and_stays_in_its_row() {
    with_gl(|gl| for size in [10, 12, 14, 16, 20, 28, 48] {
        let mut atlas = test_atlas(gl, size);
        let mut text = crate::gpu::LcdTextRendererInstanced::new(gl, LcdMode::Grayscale).unwrap();
        let mut curly = crate::gpu::CurlyRenderer::new(gl).unwrap();
        let (w, h, a) = (atlas.cell_width, atlas.cell_height, atlas.ascent);
        let wave = crate::cell_ink::CurlyWave::new(w, h, a);
        unsafe { gl.clear_color(0., 0., 0., 1.); gl.clear(glow::COLOR_BUFFER_BIT); }
        text.begin(); curly.begin();
        text.push_rect(0., h, w * 8., h, [0., 0., 0.2, 1.], &atlas);
        text.push_text_with_bg("gypqj_te", 0., (h + a).round(), [1.; 4], [0., 0., 0.2], &atlas);
        curly.push_curly(0., h + wave.top, w * 8., h - wave.top, [1., 0., 0., 1.],
            wave.amplitude, wave.wavelength, wave.thickness, h + wave.center, (0., w * 8.));
        atlas.upload_if_dirty(gl);
        text.flush(gl, &atlas, 256, 256);
        curly.flush(gl, 256, 256);
        let p = read(gl);
        let red = |x: usize, y: usize| { let i = (y * 256 + x) * 4; p[i] > p[i + 1].saturating_add(15) };
        let end = (w as usize * 8).min(256);
        for x in 0..end { assert!((h as usize..2 * h as usize).any(|y| red(x, y)), "{size}px gap at {x}"); }
        for y in (0..h as usize).chain(2 * h as usize..256) { assert!(!(0..256).any(|x| red(x, y)), "{size}px spills to row {y}"); }
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL and DejaVu Sans Mono"]
fn font_box_lines_join_between_cells() {
    with_gl(|gl| for size in [12, 13, 14, 16, 20, 24, 28] {
        let mut atlas = test_atlas(gl, size);
        let mut text = crate::gpu::LcdTextRendererInstanced::new(gl, LcdMode::Grayscale).unwrap();
        let (w, h, a) = (atlas.cell_width, atlas.cell_height, atlas.ascent);
        unsafe { gl.clear_color(0., 0., 0., 1.); gl.clear(glow::COLOR_BUFFER_BIT); }
        for (row, line) in ["╔═╦═╗┏┓", "║ ║ ║┃┃", "╚═╩═╝┗┛"].iter().enumerate() {
            for (col, ch) in line.chars().enumerate() {
                atlas.ensure_glyph(ch);
                text.push_char_with_bg(ch, col as f32 * w, row as f32 * h + a.round(), [1.; 4], [0.; 3], 0., &atlas);
            }
        }
        atlas.upload_if_dirty(gl);
        text.flush(gl, &atlas, 256, 256);
        let p = read(gl);
        let row = |y: usize, c: usize| p[(y * 256 + c * w as usize) * 4..][..w as usize * 4].to_vec();
        // No blank or faded row where the vertical arms of two cells meet.
        let ink = |y: usize, c: usize| row(y, c).chunks(4).map(|q| q[0]).max().unwrap();
        for c in [0, 4, 5, 6] {
            let mid = ink(h as usize * 3 / 2, c);
            for y in h as usize - 2..2 * h as usize + 2 {
                assert!(ink(y, c).abs_diff(mid) < 8, "{size}px column {c} row {y}: {} of {mid}", ink(y, c));
            }
        }
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL"]
fn dense_emoji_keep_every_batch() {
    use crate::font::emoji::{EmojiAtlas, EmojiGlyph};
    with_gl(|gl| {
        let mut renderer = crate::gpu::EmojiRenderer::new(gl).unwrap();
        let mut atlas = EmojiAtlas::new(None);
        let glyph = EmojiGlyph { width: 8, height: 8, data: vec![255; 8 * 8 * 4] };
        let g = atlas.add_glyph(1, glyph, 4).unwrap();
        atlas.upload_if_dirty(gl);
        for count in [1024, 1025, 8192, 8193, 16385, 3] {
            renderer.begin();
            for i in 0..count {
                renderer.push_emoji((i % 256) as f32, (i / 256) as f32, 1., 1.,
                    g.uv_x, g.uv_y, g.uv_w, g.uv_h);
            }
            // SAFETY: with_gl owns the current 256x256 surface.
            unsafe { gl.clear_color(0., 0., 0., 1.); gl.clear(glow::COLOR_BUFFER_BIT); }
            renderer.flush(gl, &atlas, 256, 256);
            for (index, pixel) in read(gl).chunks_exact(4).enumerate() {
                assert_eq!(pixel[0] > 128, index < count, "count {count} pixel {index}");
            }
        }
        atlas.destroy(gl);
        renderer.destroy(gl);
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL"]
fn narrow_emoji_average_their_texels() {
    use crate::font::emoji::{EmojiAtlas, EmojiGlyph};
    with_gl(|gl| {
        // Cover an exact 2x reduction, fractional one- and two-cell sizes
        // and 5x reduction, where four taps miss the middle texel entirely.
        let mut r = crate::gpu::EmojiRenderer::new(gl).unwrap();
        for (side, width) in [(40, 20), (40, 10), (44, 10), (46, 10), (46, 20), (50, 10)] {
            let mut emoji = EmojiAtlas::new(None);
            let mut images = Vec::new();
            for period in [2, 3, 4, 5] {
                let data = (0..side * side).flat_map(|i| {
                    let c = if i % side % period == period / 2 { 255 } else { 0 };
                    [c, c, c, 255]
                }).collect();
                let glyph = EmojiGlyph { width: side, height: side, data };
                images.push((period, emoji.add_glyph(period as u16, glyph, side / 2).unwrap()));
            }
            emoji.upload_if_dirty(gl);
            for rotation in [0, 90] {
                r.set_rotation(rotation);
                r.begin();
                for &(period, g) in &images {
                    r.push_emoji(10., (period * 32) as f32, width as f32, width as f32, g.uv_x, g.uv_y, g.uv_w, g.uv_h);
                }
                unsafe { gl.clear_color(0., 0., 0., 1.); gl.clear(glow::COLOR_BUFFER_BIT); }
                r.flush(gl, &emoji, 256, 256);
                let pixels = read(gl);
                let span = side as f32 / width as f32;
                for &(period, _) in &images {
                    for col in 0..width {
                        let left = col as f32 * span;
                        let white: f32 = (0..side).filter(|i| i % period == period / 2)
                            .map(|i| ((i as f32 + 1.).min(left + span) - (i as f32).max(left)).max(0.)).sum();
                        let expected = (crate::cell_ink::linear_to_srgb(white / span) * 255.).round() as u8;
                        let (x, y) = (10 + col, period * 32 + 5);
                        let (x, y) = if rotation == 0 { (x, y) } else { (255 - y, x) };
                        let value = pixels[((y * 256 + x) * 4) as usize];
                        assert!(value.abs_diff(expected) <= 2,
                            "{side}→{width} period {period} col {col} rotation {rotation}: {value} vs {expected}");
                    }
                }
            }
            emoji.destroy(gl);
        }
        r.destroy(gl);
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL, DejaVu Sans, DejaVu Serif and DejaVu Sans Mono"]
fn every_style_of_a_character_uses_one_fallback_font() {
    use crate::font::lcd_atlas::FontStyle;
    with_gl(|gl| {
        let load = |family| {
            let face = crate::font::fontconfig::FontFinder::new().unwrap().find_font(family).unwrap();
            crate::font::FtFont::load(crate::font::freetype::FaceSource::File(face), 20,
                LcdMode::Grayscale, LcdFilterMode::Default, None, HintingMode::Light).unwrap()
        };
        // Both fallbacks have the first character. Only the order in which
        // text needed them differs.
        let glyphs = |fonts: &[&'static str], early: bool| {
            let mut atlas = LcdGlyphAtlas::new(gl, load("DejaVu Sans Mono"), 20, None, None,
                LcdMode::Grayscale, LcdFilterMode::Default, None, true, HintingMode::Light).unwrap();
            for (i, font) in fonts.iter().enumerate() {
                let face = crate::font::fontconfig::FontFinder::new().unwrap().find_font(font).unwrap();
                atlas.add_fallback(std::rc::Rc::new(face), load(font));
                if i == 0 && early { atlas.ensure_glyph('Ҵ'); }
            }
            atlas.ensure_glyph('Ҵ');
            atlas.ensure_glyph_phased('Ҵ', 0.5);
            atlas.ensure_glyph_styled('Ҵ', FontStyle::Bold, 0.);
            [atlas.get_glyph('Ҵ'), atlas.get_glyph_phased('Ҵ', 0.5), atlas.get_glyph_styled('Ҵ', 0., FontStyle::Bold)]
                .map(|g| { let g = g.unwrap(); (g.width, g.height, g.bearing_x, g.bearing_y, g.advance) })
        };
        let (sans, serif) = (glyphs(&["DejaVu Sans"], false), glyphs(&["DejaVu Serif"], false));
        for i in 0..3 { assert_ne!(sans[i], serif[i]); }
        assert_eq!(glyphs(&["DejaVu Sans", "DejaVu Serif"], true), sans);
        assert_eq!(glyphs(&["DejaVu Sans", "DejaVu Serif"], false), serif);
        // Evict the original face while its regular glyph stays in the atlas.
        let mut faces = ["DejaVu Serif"; 33];
        faces[0] = "DejaVu Sans";
        assert_eq!(glyphs(&faces, true), sans);
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL, DejaVu Sans Mono and Noto Sans CJK JP with bold"]
fn automatic_cjk_matches_configured_face() {
    use crate::font::lcd_atlas::FontStyle::*;
    with_gl(|gl| {
        let find = |family| crate::font::fontconfig::FontFinder::new().unwrap().find_font(family).unwrap();
        let load = |family| crate::font::FtFont::load(crate::font::freetype::FaceSource::File(find(family)), 16,
            LcdMode::Grayscale, LcdFilterMode::Default, None, HintingMode::Light).unwrap();
        let glyphs = |automatic: bool| {
            let family = "Noto Sans CJK JP";
            let cjk = (!automatic).then(|| load(family));
            let mut atlas = LcdGlyphAtlas::new(gl, load("DejaVu Sans Mono"), 16, None, cjk,
                LcdMode::Grayscale, LcdFilterMode::Default, None, true, HintingMode::Light).unwrap();
            if automatic {
                atlas.add_fallback(std::rc::Rc::new(find(family)), load(family));
            }
            let mut result = Vec::new();
            for size in [16., 18., 14.] {
                atlas.resize(size);
                for ch in ['警', 'ぼ', '。'] {
                    for style in [Bold, Regular, Italic, BoldItalic] {
                        for phase in [0., 0.35, 0.7] {
                            atlas.ensure_glyph_styled(ch, style, phase);
                            let g = atlas.get_glyph_styled(ch, phase, style).unwrap();
                            result.push((g.width, g.height, g.bearing_x, g.bearing_y, g.advance, g.curve_tone, atlas.gray_mask(g)));
                        }
                    }
                }
            }
            result
        };
        let expected = glyphs(false);
        for (i, (a, b)) in glyphs(true).iter().zip(expected.iter()).enumerate() {
            assert_eq!(a, b, "sample {i}");
        }
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL, DejaVu Sans and DejaVu Sans Mono"]
fn wide_fallback_symbols_fit_one_cell() {
    with_gl(|gl| for size in [12, 16, 20, 28] {
        let load = |family| {
            let face = crate::font::fontconfig::FontFinder::new().unwrap().find_font(family).unwrap();
            crate::font::FtFont::load(crate::font::freetype::FaceSource::File(face), size,
                LcdMode::Grayscale, LcdFilterMode::Default, None, HintingMode::Light).unwrap()
        };
        let mut atlas = LcdGlyphAtlas::new(gl, load("DejaVu Sans Mono"), size, None, Some(load("DejaVu Sans")),
            LcdMode::Grayscale, LcdFilterMode::Default, None, false, HintingMode::Light).unwrap();
        atlas.ensure_glyph('①');
        assert!(atlas.get_glyph('①').unwrap().width as f32 > atlas.cell_width + 1.);
        let fitted = atlas.fitted_icon('①').expect("not fitted");
        // One antialiased pixel may touch each neighbor.
        assert!(fitted.bearing_x >= -1. && fitted.bearing_x + fitted.width as f32 <= atlas.cell_width + 1., "{size}px {fitted:?}");
        assert!(atlas.fitted_icon('→').is_none());
    });
}

#[cfg(test)]
fn nerd_atlas(gl: &glow::Context, size: u32, mode: LcdMode, primary: Option<std::ffi::OsString>) -> LcdGlyphAtlas {
    use crate::font::fontconfig::FontMatch;
    let load = |path| {
        let face = FontMatch { path, family: String::new(), index: 0 };
        crate::font::FtFont::load(crate::font::freetype::FaceSource::File(face), size,
            mode, LcdFilterMode::Default, None, HintingMode::Light).unwrap()
    };
    let nerd = load(std::env::var_os("BCON_TEST_NERD_FONT").unwrap().into());
    let (main, symbols) = match primary {
        Some(path) => (load(path.into()), Some(nerd)),
        None => (nerd, None),
    };
    LcdGlyphAtlas::new(gl, main, size, symbols, None,
        mode, LcdFilterMode::Default, None, true, HintingMode::Light).unwrap()
}

#[test]
#[ignore = "requires Mesa surfaceless EGL and BCON_TEST_NERD_FONT; optional BCON_TEST_TEXT_FONT"]
fn styled_nerd_icons_leave_the_next_cell_untouched() {
    with_gl(|gl| for size in [12, 16, 20] {
        for mode in [LcdMode::Grayscale, LcdMode::LcdHorizontal, LcdMode::LcdVertical] {
            let mut atlas = nerd_atlas(gl, size, mode, std::env::var_os("BCON_TEST_TEXT_FONT"));
            let mut text = crate::gpu::LcdTextRendererInstanced::new(gl, mode).unwrap();
            let (w, h) = (atlas.cell_width as usize, atlas.cell_height as usize);
            let ascent = atlas.ascent.round();
            // Draw a blank + x control, followed by four attributes of each
            // icon + x. Replay the neighbors as for a block cursor on x.
            text.begin();
            for (row, bg) in [0., 1.].into_iter().enumerate() {
                let y = (row * h) as f32;
                for (group, ch) in [' ', '\u{f07b}', '\u{f1d3}', '\u{f418}'].into_iter().enumerate() {
                    let x = (group * 3 * w) as f32;
                    for (style, sgr) in ["0", "1", "3", "1;3"].into_iter().enumerate() {
                        let mut term = crate::terminal::Terminal::for_test(3, 1);
                        term.process_output(format!("\x1b[{sgr}m{ch}\x1b[mx").as_bytes());
                        let x = x + w as f32;
                        let y = y + (style * 2 * h) as f32;
                        if group == 0 { text.push_rect(0., y, 256., h as f32, [bg, bg, bg, 1.], &atlas); }
                        crate::cell_ink::draw_block_text(&mut text, &mut atlas, &term.grid, None, None, crate::cell_ink::BlockText {
                            row: 0, cursor: 1, x, y, baseline: y + ascent, width: w as f32,
                            fg: [1. - bg, 1. - bg, 1. - bg, 1.], bg: [bg; 3], blink_visible: true,
                        });
                    }
                }
            }
            atlas.upload_if_dirty(gl);
            text.flush(gl, &atlas, 256, 256);
            let pixels = read(gl);
            let cell = |x: usize, y: usize| pixels.chunks_exact(1024).skip(y * h).take(h)
                .flat_map(|line| &line[x * w * 4..(x + 1) * w * 4]).copied().collect::<Vec<_>>();
            for row in 0..8 {
                assert!(cell(1, row) != cell(0, row), "missing x");
                for x in [3, 6, 9] {
                    assert!(cell(x, row) != cell(0, row), "missing icon");
                    assert!(cell(x, row) == cell(x, row % 2), "attribute changed icon {size}px {mode:?} {row} {x}");
                    assert!(cell(x + 1, row) == cell(1, row), "x overlap {size}px {mode:?} {row} {x}");
                }
            }
            text.destroy(gl);
            atlas.destroy(gl);
        }
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL and BCON_TEST_NERD_FONT"]
fn nerd_progress_frames_join_and_clear() {
    with_gl(|gl| for size in [12, 16, 20] {
        // Fira Code owns the same codepoints. Test it separately below.
        let mut atlas = nerd_atlas(gl, size, LcdMode::Grayscale, None);
        let mut text = crate::gpu::LcdTextRendererInstanced::new(gl, LcdMode::Grayscale).unwrap();
        let (w, h, ascent) = (atlas.cell_width, atlas.cell_height, atlas.ascent);
        for ch in '\u{ee06}'..='\u{ee0b}' { assert!(atlas.progress_bar(ch).is_none()); }
        for bg in [0., 1.] {
            // Write ten cells, as individual blocks under the cursor. Compare
            // each return frame to the corresponding regular-weight frame.
            let mut frame = |count: usize, sgr: &str, clear: bool| {
                let mut term = crate::terminal::Terminal::for_test(11, 1);
                let bar: String = (0..10).map(|i| {
                    let end = match i { 0 => 0, 9 => 2, _ => 1 };
                    char::from_u32(if i < count { 0xee03 } else { 0xee00 } + end).unwrap()
                }).collect();
                term.process_output(format!("\x1b[{sgr}m{bar}").as_bytes());
                text.begin();
                text.push_rect(0., 0., 256., h, [bg, bg, bg, 1.], &atlas);
                for cursor in 0..if clear { 0 } else { 10 } {
                    assert!(crate::cell_ink::progress_bar(term.grid.cell(0, cursor), &mut atlas).is_some());
                    crate::cell_ink::draw_block_text(&mut text, &mut atlas, &term.grid, None, None, crate::cell_ink::BlockText {
                        row: 0, cursor, x: cursor as f32 * w, y: 0., baseline: ascent, width: w,
                        fg: [1. - bg, 1. - bg, 1. - bg, 1.], bg: [bg; 3], blink_visible: true,
                    });
                }
                atlas.upload_if_dirty(gl);
                text.flush(gl, &atlas, 256, 256);
                let width = 10 * w as usize + 1;
                let mut pixels = vec![0; width * h as usize * 4];
                // SAFETY: the current 256² target contains the entire strip.
                unsafe {
                    gl.read_pixels(0, 256 - h as i32, width as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE,
                        glow::PixelPackData::Slice(&mut pixels));
                }
                let mask: Vec<_> = pixels.iter().step_by(4).map(|&v| v != (bg * 255.) as u8).collect();
                assert!(mask.chunks_exact(width).all(|row| !row[width - 1]));
                if !clear { assert!(mask.chunks_exact(width).any(|row| row[..width - 1].iter().all(|&v| v))); }
                mask
            };
            let reference: Vec<_> = (0..=10).map(|i| frame(i, "0", false)).collect();
            let ink = |mask: &[bool]| mask.iter().filter(|&&v| v).count();
            assert!(reference.windows(2).all(|pair| ink(&pair[0]) < ink(&pair[1])));
            for i in (0..=10).rev() { assert!(reference[i] == frame(i, "1;3", false)); }
            assert_eq!(ink(&frame(0, "0", true)), 0);
        }
        text.destroy(gl);
        atlas.destroy(gl);
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL, BCON_TEST_NERD_FONT and Fira Code as BCON_TEST_TEXT_FONT"]
fn primary_private_use_glyph_wins_over_nerd_bars() {
    with_gl(|gl| {
        let primary = std::env::var_os("BCON_TEST_TEXT_FONT").expect("set BCON_TEST_TEXT_FONT to Fira Code");
        let mut atlas = nerd_atlas(gl, 16, LcdMode::Grayscale, Some(primary));
        for ch in '\u{ee00}'..='\u{ee05}' {
            assert!(atlas.progress_bar(ch).is_none());
            let cell = crate::terminal::grid::Cell {
                grapheme: ch.to_string().into(), attrs: crate::terminal::grid::CellAttrs::ITALIC,
                ..Default::default()
            };
            assert_eq!(crate::cell_ink::rendered_style(&cell, &mut atlas), crate::font::lcd_atlas::FontStyle::Italic);
        }
        atlas.destroy(gl);
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL and DejaVu Sans Mono"]
fn powerline_outline_instances() {
    with_gl(|gl| {
        for size in [12, 16, 20] {
            let mut atlas = test_atlas(gl, size);
            let mut text = crate::gpu::LcdTextRendererInstanced::new(gl, LcdMode::Grayscale).unwrap();
            let (w, h) = (atlas.cell_width, atlas.cell_height);
            // Two rows of mirrored separators. Measure only the submitted
            // rows, including one background run per row.

            for (label, rows) in [("first", 2), ("repeat", 2), ("edit", 1), ("full", 2)] {
                text.begin();
                for row in 0..rows {
                    text.push_rect(0., row as f32 * h, 2. * w, h, [0., 0., 0., 1.], &atlas);
                }
                let backgrounds = text.instance_count();
                let mut counts = Vec::new();
                for row in 0..rows {
                    for ch in ['\u{e0b1}', '\u{e0b3}'] {
                        let start = text.instance_count();
                        let shape = crate::drawing::cell_mask::Shape::for_char(ch).unwrap();
                        let x = if ch == '\u{e0b1}' { 0. } else { w };
                        text.push_cell_mask(shape, [x, row as f32 * h, w, h], [1.; 4], [0.; 3], &mut atlas);
                        counts.push(text.instance_count() - start);
                    }
                }
                eprintln!("{w}x{h} {label} backgrounds={backgrounds} foreground={counts:?}");
                assert_eq!(backgrounds, rows);
                assert!(counts.iter().all(|&count| count == 1));
                atlas.upload_if_dirty(gl);
                text.flush(gl, &atlas, 256, 256);
            }
            text.destroy(gl);
            atlas.destroy(gl);
        }
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL and DejaVu Sans Mono"]
fn powerline_mask_matches_cursor_and_atlas_fallback() {
    with_gl(|gl| {
        let fbo = crate::gpu::Fbo::new(gl, 256, 256).unwrap();
        for mode in [LcdMode::Grayscale, LcdMode::LcdHorizontal, LcdMode::LcdVertical] {
            let mut atlas = test_atlas_mode(gl, 16, mode);
            let mut text = crate::gpu::LcdTextRendererInstanced::new(gl, mode).unwrap();
            // A generated mask should bypass all text-specific adjustments.
            text.set_contrast(1.5);
            text.set_stem_darkening(0.15);
            text.set_gamma(1.75);
            text.set_subpixel_bgr(true);
            for size in [16, 12, 20, 16] {
                atlas.resize(size as f32);
                for ch in ['\u{e0b1}', '\u{e0b3}'] {
                    let shape = crate::drawing::cell_mask::Shape::for_char(ch).unwrap();
                    let mut term = crate::terminal::Terminal::for_test(4, 1);
                    term.process_output(ch.to_string().as_bytes());
                    let (w, h) = (atlas.cell_width, atlas.cell_height);
                    for (fg, bg, video) in [
                        ([1.; 4], [0.; 3], false),
                        ([0., 0., 0., 1.], [1.; 3], false),
                        ([0.8, 0.3, 0.6, 0.7], [0.2, 0.6, 0.4], true),
                    ] {
                        let mut render = |atlas: &mut LcdGlyphAtlas, cursor: bool| {
                            fbo.clear(gl, bg[0], bg[1], bg[2], 0.);
                            text.begin();
                            if cursor {
                                crate::cell_ink::draw_block_text(&mut text, atlas, &term.grid, None, None, crate::cell_ink::BlockText {
                                    row: 0, cursor: 0, x: 0., y: 0., width: w, baseline: atlas.ascent,
                                    fg, bg, blink_visible: true,
                                });
                            } else {
                                text.push_cell_mask(shape, [0., 0., w, h], fg, bg, atlas);
                            }
                            let n = text.instance_count();
                            atlas.upload_if_dirty(gl);
                            if video { text.flush_over_video(gl, atlas, 256, 256); }
                            else { text.flush(gl, atlas, 256, 256); }
                            (n, read(gl))
                        };
                        let (n, expected) = render(&mut atlas, false);
                        assert_eq!(n, 1);
                        let (n, cursor) = render(&mut atlas, true);
                        assert_eq!(n, 1);
                        assert!(cursor == expected);
                        assert!(cursor.chunks_exact(4).any(|p| p[3] != 0));
                        if video { assert!(cursor.chunks_exact(4).all(|p| matches!(p[3], 0 | 255))); }

                        // Fill the atlas after a reset. A cold mask now requires
                        // individual pixels and must recover after recycling.
                        atlas.resize(24.);
                        atlas.resize(size as f32);
                        atlas.atlas_height = 64;
                        for id in 1..2000 {
                            atlas.ensure_glyph_id(crate::font::lcd_atlas::GlyphKey { font_idx: 0, glyph_id: id, joined: false });
                            if atlas.is_full() { break; }
                        }
                        assert!(atlas.is_full());
                        let (n, fallback) = render(&mut atlas, false);
                        assert!(n > 1);
                        let max_diff = expected.iter().zip(&fallback).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                        assert!(max_diff <= 1, "{mode:?} {size} {ch} {fg:?} difference {max_diff}");
                        atlas.atlas_height = crate::font::lcd_atlas::ATLAS_SIDE;
                        assert!(atlas.recycle_if_full());
                        assert!(render(&mut atlas, false).1 == expected);
                    }
                }
            }
            text.destroy(gl);
            atlas.destroy(gl);
        }
        fbo.destroy(gl);
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL and DejaVu Sans Mono"]
fn diagonal_blocks_keep_their_cell_and_cursor_coverage() {
    with_gl(|gl| {
        let fbo = crate::gpu::Fbo::new(gl, 256, 256).unwrap();
        let mut atlas = test_atlas(gl, 16);
        let mut text = crate::gpu::LcdTextRendererInstanced::new(gl, LcdMode::Grayscale).unwrap();
        let chars: String = ('\u{1fb3c}'..='\u{1fb67}').collect();
        let mut term = crate::terminal::Terminal::for_test(48, 1);
        term.process_output(chars.as_bytes());
        // Render each character directly, then replay the same grid cells
        // through the block cursor. Test both normal and double width masks.
        for width in [10., 20.] {
            let mut render = |cursor| {
                fbo.clear(gl, 0., 0., 0., 0.);
                text.begin();
                for (i, ch) in chars.chars().enumerate() {
                    assert_eq!(term.grid.cell(0, i).ch(), ch);
                    let x = (i % 11) as f32 * width;
                    let y = (i / 11) as f32 * atlas.cell_height;
                    if cursor {
                        crate::cell_ink::draw_block_text(&mut text, &mut atlas, &term.grid, None, None, crate::cell_ink::BlockText {
                            row: 0, cursor: i, x, y, width, baseline: y + 15.,
                            fg: [1.; 4], bg: [0.; 3], blink_visible: true,
                        });
                    } else {
                        let shape = crate::drawing::cell_mask::Shape::for_char(ch).unwrap();
                        text.push_cell_mask(shape, [x, y, width, atlas.cell_height], [1.; 4], [0.; 3], &mut atlas);
                    }
                }
                assert_eq!(text.instance_count(), 44);
                atlas.upload_if_dirty(gl);
                text.flush(gl, &atlas, 256, 256);
                read(gl)
            };
            let pixels = render(false);
            assert!(render(true) == pixels);
            let (w, h) = (width as usize, atlas.cell_height as usize);
            for y in 0..2*h {
                for x in 0..11*w {
                    let index = (y * 256 + x) * 4 + 3;
                    assert_eq!(u16::from(pixels[index]) + u16::from(pixels[index + 2*h*256*4]), 255);
                }
            }
        }
        fbo.destroy(gl);
        text.destroy(gl);
        atlas.destroy(gl);
    });
}


#[test]
#[ignore = "requires Mesa surfaceless EGL and DejaVu Sans Mono"]
fn recycled_atlases_match_a_fresh_frame() {
    use crate::font::emoji::{EmojiAtlas, EmojiGlyph};
    use crate::font::lcd_atlas::GlyphKey;

    with_gl(|gl| {
        let mut atlas = test_atlas(gl, 16);
        let mut emoji = EmojiAtlas::new(None);
        // Keep the text texture stride. Emoji UVs require a square packing limit.
        atlas.atlas_height = 64;
        emoji.width = 128;
        emoji.height = 128;
        let mut text = crate::gpu::LcdTextRendererInstanced::new(gl, LcdMode::Grayscale).unwrap();
        let mut icons = crate::gpu::EmojiRenderer::new(gl).unwrap();
        let solid = |color: [u8; 4]| EmojiGlyph {
            width: 32, height: 32, data: color.repeat(32 * 32),
        };
        let mut frame = |atlas: &mut LcdGlyphAtlas, emoji: &mut EmojiAtlas| {
            unsafe {
                gl.clear_color(0., 0., 0., 1.);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            text.begin();
            for ch in "AδéZ".chars() {
                atlas.ensure_glyph(ch);
                assert!(atlas.get_glyph(ch).unwrap().curve_tone);
            }
            text.push_text_with_bg("AδéZ", 8., 24., [1.; 4], [0.; 3], atlas);
            atlas.upload_if_dirty(gl);
            text.flush(gl, atlas, 256, 256);
            icons.begin();
            for (i, color) in [[255, 0, 0, 255], [0, 255, 0, 255]].into_iter().enumerate() {
                let g = emoji.add_glyph(i as u16, solid(color), 16).unwrap();
                icons.push_emoji(8. + 20. * i as f32, 32., 16., 16., g.uv_x, g.uv_y, g.uv_w, g.uv_h);
            }
            emoji.upload_if_dirty(gl);
            icons.flush(gl, emoji, 256, 256);
            read(gl)
        };
        let expected = frame(&mut atlas, &mut emoji);
        assert!(expected[..32 * 256 * 4].chunks_exact(4).any(|p| p[0] > 128));
        for (x, channel) in [(16, 0), (36, 1)] {
            assert_eq!(expected[(40 * 256 + x) * 4 + channel], 255);
        }
        for _ in 0..2 {
            for glyph_id in 1..2000 {
                atlas.ensure_glyph_id(GlyphKey { font_idx: 0, glyph_id, joined: false });
                if atlas.is_full() { break; }
            }
            for id in 2..32 {
                if emoji.add_glyph(id, solid([0, 0, 255, 255]), 16).is_none() { break; }
            }
            atlas.upload_if_dirty(gl);
            emoji.upload_if_dirty(gl);
            assert!(atlas.recycle_if_full());
            assert!(emoji.recycle_if_full());
            assert!(atlas.get_glyph('δ').is_none());
            assert!(frame(&mut atlas, &mut emoji) == expected);
            assert!(!atlas.recycle_if_full());
            assert!(!emoji.recycle_if_full());
        }
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL and Noto Sans Mono CJK JP"]
fn primary_japanese_face_uses_cell_fit_at_every_phase() {
    use crate::font::freetype::{FaceSource, FtFont, SubpixelPhase};
    with_gl(|gl| {
        let face = crate::font::fontconfig::FontFinder::new().unwrap()
            .find_font("Noto Sans Mono CJK JP").unwrap();
        let load = || FtFont::load(FaceSource::File(face.clone()), 16, LcdMode::Grayscale,
            LcdFilterMode::Default, None, HintingMode::Light).unwrap();
        let mut font = load();
        let mut atlas = LcdGlyphAtlas::new(gl, load(), 16, None, None, LcdMode::Grayscale,
            LcdFilterMode::Default, None, true, HintingMode::Light).unwrap();
        assert_eq!(atlas.cell_width, 8.);
        for ch in ['警', '報', 'か', 'A'] {
            atlas.ensure_glyph(ch);
            for x in [0., 0.33, 0.67] {
                let phase = SubpixelPhase::from_frac(x);
                let raw = font.rasterize_with_phase(ch, phase).unwrap();
                if x > 0. { atlas.ensure_glyph_phased(ch, x); }
                let g = atlas.get_glyph_phased(ch, x).unwrap();
                assert_eq!(g.advance, raw.advance);
                let extra = u32::from(ch == '警');
                assert_eq!(g.height, raw.height + extra, "{ch} at {phase:?}");
                assert_eq!(g.bearing_y, raw.bearing_y as f32 + extra as f32);
                if ch == 'か' { assert!(g.curve_tone); }
            }
        }
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL, JetBrains Mono and Fira Code with their native styles"]
fn native_style_operators_respect_grid_and_highlight_boundaries() {
    use crate::font::{shaper::TextShaper, FontFinder};
    use crate::terminal::grid::{CellAttrs, Color, Grid};
    with_gl(|gl| {
        let finder = FontFinder::new().unwrap();
        let fbo = crate::gpu::Fbo::new(gl, 256, 256).unwrap();
        let mut renderer = crate::gpu::LcdTextRendererInstanced::new(gl, LcdMode::Grayscale).unwrap();
        for family in ["JetBrains Mono", "Fira Code"] {
            let face = finder.find_font(family).unwrap();
            let bytes = std::fs::read(&face.path).unwrap();
            let mut shaper = TextShaper::new(&bytes, face.index).unwrap();
            let font = crate::font::FtFont::load(crate::font::freetype::FaceSource::File(face), 16,
                LcdMode::Grayscale, LcdFilterMode::Default, None, HintingMode::Light).unwrap();
            let mut atlas = LcdGlyphAtlas::new(gl, font, 16, None, None, LcdMode::Grayscale,
                LcdFilterMode::Default, None, false, HintingMode::Light).unwrap();
            for size in (12..=24).rev().chain([16]) {
                atlas.resize(size as f32);
                for attrs in [CellAttrs::BOLD, CellAttrs::ITALIC, CellAttrs::BOLD | CellAttrs::ITALIC] {
                    let mut grid = Grid::new(2, 1);
                    grid.set_attr(attrs);
                    grid.put_char('-');
                    grid.put_char('>');
                    let row = grid.display_row(0, 0).unwrap();
                    let style = crate::cell_ink::cell_font_style(attrs);
                    let native = family == "JetBrains Mono" || attrs == CellAttrs::BOLD;
                    let shaped = shaper.shape_render_row(row, None, None, &[], Some(&mut atlas)).to_vec();
                    if native {
                        // Compare to an independent shape using the exact sibling.
                        let sibling = finder.find_style(family, attrs.contains(CellAttrs::BOLD),
                            attrs.contains(CellAttrs::ITALIC)).unwrap();
                        let data = std::fs::read(sibling.path).unwrap();
                        let face = rustybuzz::Face::from_slice(&data, sibling.index).unwrap();
                        let mut buffer = rustybuzz::UnicodeBuffer::new();
                        buffer.push_str("->");
                        let reference = rustybuzz::shape(&face, &[], buffer);
                        assert_eq!(reference.len(), 2);
                        fbo.clear(gl, 1., 1., 1., 1.);
                        renderer.begin();
                        for (col, (slot, info)) in shaped.iter().zip(reference.glyph_infos()).enumerate() {
                            let glyph = slot.unwrap();
                            assert_eq!(glyph.cell_span, 1);
                            assert_eq!(u32::from(glyph.glyph_id), info.glyph_id);
                            let key = glyph.key(style);
                            let cached = atlas.resolve_glyph_id(key).unwrap();
                            assert_eq!(cached.advance, atlas.cell_width);
                            let x = (col + 1) as f32 * atlas.cell_width;
                            renderer.push_glyph_with_info(&glyph.placed(cached), x, 40., [0., 0., 0., 1.], [1.; 3], 1.);
                        }
                        atlas.upload_if_dirty(gl);
                        renderer.flush(gl, &atlas, 256, 256);
                        let image = read(gl);
                        // The shaft must remain solid where two glyph pieces
                        // overlap, including when the first piece is blank.
                        let seam = 2 * atlas.cell_width as usize;
                        let weight = |x| (10..48).map(|y: usize| {
                            255 - image[4 * (y * 256 + x)]
                        }).max().unwrap();
                        assert!(weight(seam - 2) > 128);
                        assert!(weight(seam - 1) >= weight(seam - 2).saturating_sub(4),
                            "{family} {style:?} {size}px");
                        assert!(weight(seam) >= weight(seam - 2).saturating_sub(4));
                    } else {
                        // Fira Code has no native italic face.
                        assert_eq!(shaped, [None; 2]);
                    }
                    for (cursor, selection, search) in [
                        (Some(0), None, &[][..]), (Some(1), None, &[][..]),
                        (None, Some((0, 1)), &[][..]), (None, None, &[(1, 2, 0)][..]),
                    ] {
                        assert_eq!(shaper.shape_render_row(row, cursor, selection, search, Some(&mut atlas)), [None; 2]);
                        assert_eq!(shaper.shape_render_row(row, None, None, &[], Some(&mut atlas)), shaped);
                    }
                    for split in 0..4 {
                        let mut mixed = Grid::new(2, 1);
                        mixed.set_attr(attrs);
                        mixed.put_char('-');
                        match split {
                            0 => mixed.reset_attrs(),
                            1 => mixed.set_bg(Color::Indexed(3)),
                            2 => mixed.set_fg(Color::Indexed(2)),
                            _ => mixed.set_attr(CellAttrs::HIDDEN),
                        }
                        mixed.put_char('>');
                        let slots = shaper.shape_render_row(mixed.display_row(0, 0).unwrap(),
                            None, None, &[], Some(&mut atlas));
                        assert!(slots[0].is_none());
                        assert_eq!(slots[1].is_some(), split == 0);
                    }
                }
            }
            if family == "Fira Code" {
                // Fira suppresses the slash ligature inside a word.
                // Distinguish the surrounding letters on cache hits too.
                for (text, changed) in [(r" /\ ", [1, 2].as_slice()), (r"a/\b", &[]),
                    ("_!=_", &[1, 2]), ("a->b", &[1, 2]), (r"a/\b", &[]), (r" /\ ", &[1, 2])]
                {
                    let mut grid = Grid::new(4, 1);
                    grid.set_attr(CellAttrs::BOLD);
                    for ch in text.chars() { grid.put_char(ch); }
                    let row = grid.display_row(0, 0).unwrap();
                    let slots = shaper.shape_render_row(row, None, None, &[], Some(&mut atlas));
                    for (i, slot) in slots.iter().enumerate() {
                        assert_eq!(slot.is_some(), changed.contains(&i), "{text} at {i}");
                    }
                }
            }
            // Overflow both row generations and the bounded segment map.
            // A glyph ID from one style/size must never be used in another.
            for i in 0..600 {
                let mut grid = Grid::new(24, 1);
                grid.set_attr(CellAttrs::BOLD);
                grid.put_char('-');
                grid.put_char('>');
                grid.put_char(' ');
                for bit in 0..10 {
                    grid.put_char(if i & (1 << bit) == 0 { '-' } else { '=' });
                }
                let row = grid.display_row(0, 0).unwrap();
                let slots = shaper.shape_render_row(row, None, None, &[], Some(&mut atlas));
                assert!(slots[..2].iter().all(Option::is_some));
            }
            let mut grid = Grid::new(2, 1);
            grid.set_attr(CellAttrs::BOLD);
            grid.put_char('-');
            grid.put_char('>');
            let row = grid.display_row(0, 0).unwrap();
            let before = shaper.shape_render_row(row, None, None, &[], Some(&mut atlas)).to_vec();
            atlas.resize(20.);
            atlas.resize(16.);
            let after = shaper.shape_render_row(row, None, None, &[], Some(&mut atlas));
            assert_eq!(after, before);
            for slot in after {
                let key = slot.unwrap().key(crate::cell_ink::cell_font_style(CellAttrs::BOLD));
                assert!(atlas.get_glyph_by_id(&key).is_none());
                assert!(atlas.resolve_glyph_id(key).is_some());
            }
            atlas.destroy(gl);
        }
        renderer.destroy(gl);
        fbo.destroy(gl);
    });
}

#[test]
#[ignore = "requires Mesa surfaceless EGL, DejaVu Sans Mono and Noto Sans CJK JP"]
fn bench_cjk_atlas_capacity() {
    use crate::font::{fontconfig::FontFinder, freetype::FaceSource, FtFont};
    with_gl(|gl| {
        let finder = FontFinder::new().unwrap();
        for size in [16, 24, 48] {
            let mode = LcdMode::Grayscale;
            let load = |name| FtFont::load(FaceSource::File(finder.find_font(name).unwrap()),
                size, mode, LcdFilterMode::Default, None, HintingMode::Light).unwrap();
            let mut atlas = LcdGlyphAtlas::new(gl, load("DejaVu Sans Mono"), size,
                None, Some(load("Noto Sans CJK JP")), mode, LcdFilterMode::Default,
                None, false, HintingMode::Light).unwrap();
            let mut count = 0;
            for ch in '一'..='鿿' {
                atlas.ensure_glyph(ch);
                if atlas.is_full() { break; }
                count += 1;
            }
            assert!(atlas.is_full(), "check CJK font coverage");
            eprintln!("{size}px: {count} ideographs before recycling");
            atlas.upload_if_dirty(gl);
            assert!(atlas.recycle_if_full());
            atlas.destroy(gl);
        }
    });
}

/// The first frame with new characters prepares all of them before it is drawn.
#[test]
#[ignore = "requires Mesa surfaceless EGL, DejaVu Sans Mono and Noto fonts"]
fn bench_new_glyphs() {
    use crate::font::{fontconfig::FontFinder, freetype::FaceSource, FtFont};
    use crate::font::{emoji::EmojiAtlas, lcd_atlas::FontStyle};
    use std::time::{Duration, Instant};
    with_gl(|gl| {
        let finder = FontFinder::new().unwrap();
        for size in [16, 32] {
            let mode = LcdMode::Grayscale;
            let load = |name| FtFont::load(FaceSource::File(finder.find_font(name).unwrap()),
                size, mode, LcdFilterMode::Default, None, HintingMode::Light).unwrap();
            let mut atlas = LcdGlyphAtlas::new(gl, load("DejaVu Sans Mono"), size,
                None, Some(load("Noto Sans CJK JP")), mode, LcdFilterMode::Default,
                None, false, HintingMode::Light).unwrap();
            let mut run = |name: &str, chars: &mut dyn Iterator<Item = char>| {
                let mut times: Vec<_> = chars.map(|ch| {
                    let start = Instant::now();
                    atlas.ensure_glyph(ch);
                    start.elapsed()
                }).collect();
                let start = Instant::now();
                atlas.upload_if_dirty(gl);
                unsafe { gl.finish(); }
                let upload = start.elapsed();
                let total: Duration = times.iter().sum();
                let first = times[0];
                times.sort_unstable();
                eprintln!("{size}px {name}: {} glyphs {:.2} ms, first {:.3}, median {:.4}, worst {:.3}, upload {:.2}",
                    times.len(), total.as_secs_f64() * 1e3, first.as_secs_f64() * 1e3,
                    times[times.len() / 2].as_secs_f64() * 1e3, times[times.len() - 1].as_secs_f64() * 1e3,
                    upload.as_secs_f64() * 1e3);
            };
            run("ASCII", &mut ('!'..='~'));
            run("kana", &mut ('ぁ'..='ヺ'));
            run("kanji", &mut ('一'..='鿿').step_by(20));
            run("hangul", &mut ('가'..='힣').step_by(20));
            for (name, range) in [("Arabic", 'ا'..='ي'), ("Devanagari", 'अ'..='ह'), ("Thai", 'ก'..='ฮ'),
                ("Georgian", 'ა'..='ჰ'), ("Cuneiform", '\u{12000}'..='\u{12020}'), ("missing", '\u{e800}'..='\u{e820}')] {
                run(name, &mut { range });
            }
            for (name, style) in [("bold", FontStyle::Bold), ("italic", FontStyle::Italic), ("bold italic", FontStyle::BoldItalic)] {
                let start = Instant::now();
                atlas.ensure_glyph_styled('A', style, 0.);
                let latin = start.elapsed();
                atlas.ensure_glyph_styled('一', style, 0.);
                let first = start.elapsed() - latin;
                for ch in ('一'..='鿿').step_by(20) { atlas.ensure_glyph_styled(ch, style, 0.); }
                eprintln!("{size}px {name}: first Latin {:.2} ms, first kanji {:.2}, 1050 kanji {:.2}",
                    latin.as_secs_f64() * 1e3, first.as_secs_f64() * 1e3, start.elapsed().as_secs_f64() * 1e3);
            }
            let mut emoji = EmojiAtlas::new(None);
            let mut times: Vec<_> = ('\u{1f600}'..='\u{1f64f}').map(|ch| {
                let start = Instant::now();
                assert!(emoji.ensure_glyph(ch, size * 5 / 4).is_some());
                start.elapsed().as_secs_f64() * 1e3
            }).collect();
            let (first, total) = (times[0], times.iter().sum::<f64>());
            times.sort_unstable_by(f64::total_cmp);
            let start = Instant::now();
            emoji.upload_if_dirty(gl);
            unsafe { gl.finish(); }
            eprintln!("{size}px emoji: {} glyphs {total:.2} ms, first {first:.2}, median {:.3}, worst {:.2}, upload {:.2}",
                times.len(), times[times.len() / 2], times[times.len() - 1], start.elapsed().as_secs_f64() * 1e3);
            emoji.destroy(gl);
            for count in [2, 4, 8, 20, 80] {
                let mut emoji = EmojiAtlas::new(None);
                let texts: Vec<_> = ('\u{1f5ff}'..).take(count + 1).map(String::from).collect();
                emoji.ensure_grapheme(&texts[0], size * 5 / 4);
                let start = Instant::now();
                emoji.prepare(texts.iter().map(|s| &s[..]), size * 5 / 4);
                eprintln!("{size}px emoji together: {count} in {:.2} ms", start.elapsed().as_secs_f64() * 1e3);
                emoji.destroy(gl);
            }
            atlas.destroy(gl);
        }
    });
}

/// Glyphs prepared together must match those prepared one by one.
#[test]
#[ignore = "requires Mesa surfaceless EGL, DejaVu Sans Mono and Noto fonts"]
fn glyph_batches_match_single_glyphs() {
    use crate::font::{emoji::EmojiAtlas, fontconfig::FontFinder, freetype::FaceSource, FtFont};
    use std::time::Instant;
    with_gl(|gl| {
        let finder = FontFinder::new().unwrap();
        for (size, mode, face) in [(16, LcdMode::Grayscale, "Noto Sans CJK JP"), (16, LcdMode::Grayscale, "main"), (12, LcdMode::Grayscale, "Noto Serif CJK JP"),
            (32, LcdMode::Grayscale, "Noto Sans CJK JP"), (16, LcdMode::LcdHorizontal, "Noto Sans CJK JP")] {
            let make = || {
                let load = |name| FtFont::load(FaceSource::File(finder.find_font(name).unwrap()),
                    size, mode, LcdFilterMode::Default, None, HintingMode::Light).unwrap();
                let (main, cjk) = if face == "main" { ("Noto Sans Mono CJK JP", None) } else { ("DejaVu Sans Mono", Some(load(face))) };
                LcdGlyphAtlas::new(gl, load(main), size, None, cjk, mode,
                    LcdFilterMode::Default, None, false, HintingMode::Light).unwrap()
            };
            let (mut together, mut single) = (make(), make());
            for (name, step, skip) in [("cold", 60, 0), ("warm", 60, 1), ("many", 20, 5), ("few", 400, 9)] {
                let chars: Vec<_> = ('ぁ'..='ヺ').step_by(3).chain('一'..='鿿').chain('가'..='힣').skip(skip).step_by(step).collect();
                let start = Instant::now();
                together.prepare(chars.iter().copied());
                let batch = start.elapsed();
                for &ch in &chars { together.ensure_glyph(ch); }
                let start = Instant::now();
                for &ch in &chars { single.ensure_glyph(ch); }
                eprintln!("{size}px {mode:?} {face} {name}: {} glyphs, together {:.2} ms, one by one {:.2} ms",
                    chars.len(), batch.as_secs_f64() * 1e3, start.elapsed().as_secs_f64() * 1e3);
                together.assert_same_glyphs(&single);
            }
            together.destroy(gl);
            single.destroy(gl);
        }
        let texts: Vec<_> = ('\u{1f600}'..='\u{1f64f}').map(String::from)
            .chain(["🇯🇵", "👩‍💻", "👍🏽"].map(String::from)).collect();
        let (mut together, mut single) = (EmojiAtlas::new(None), EmojiAtlas::new(None));
        together.prepare(texts.iter().map(|s| &s[..]), 20);
        for atlas in [&mut together, &mut single] {
            for text in &texts { assert!(atlas.ensure_grapheme(text, 20).is_some()); }
        }
        together.assert_same_glyphs(&single);
    });
}

/// CPU time to prepare a full screen of each kind of content, and a hash of
/// the pixels to compare two versions. BCON_BENCH_FONT selects the main font,
/// BCON_BENCH_ONLY one kind of content. BCON_BENCH_SAVE names a directory for
/// the pixels.
#[test]
#[ignore = "requires Mesa surfaceless EGL and the fonts of a desktop"]
fn bench_pane_build() {
    pane_bench::<1920, 1080>(false);
}

/// GPU timeline intervals, without a window system or scanout. The driver
/// may include idle time between commands in a query.
#[test]
#[ignore = "requires GLES3, EXT_disjoint_timer_query and desktop fonts"]
fn bench_gpu_timers() {
    pane_bench::<1920, 1080>(true);
    pane_bench::<3840, 2160>(true);
}

fn gpu_samples(gl: &glow::Context, name: &str, mut draw: impl FnMut()) {
    const DISJOINT: u32 = 0x8fbb;
    // SAFETY: the caller has a current GLES3 context with the timer extension.
    // Read results only after submitting a batch to avoid a stall per draw.
    unsafe {
        assert_eq!(gl.get_error(), glow::NO_ERROR);
        let queries: Vec<_> = (0..8).map(|_| gl.create_query().unwrap()).collect();
        let mut gpu = Vec::new();
        let mut wall = Vec::new();
        for batch in 0..9 {
            gl.finish();
            gl.get_parameter_i32(DISJOINT);
            let start = Instant::now();
            for &query in &queries {
                gl.begin_query(glow::TIME_ELAPSED, query);
                draw();
                gl.end_query(glow::TIME_ELAPSED);
            }
            gl.finish();
            let avg = start.elapsed().as_secs_f64() * 1e6 / queries.len() as f64;
            let times: Vec<_> = queries.iter().map(|&q|
                gl.get_query_parameter_u32(q, glow::QUERY_RESULT)).collect();
            let disjoint = gl.get_parameter_i32(DISJOINT);
            assert_eq!(gl.get_error(), glow::NO_ERROR, "{name}");
            if batch != 0 && disjoint == 0 {
                assert!(!times.contains(&u32::MAX), "timer overflow");
                gpu.extend(times);
                wall.push(avg);
            }
        }
        for q in queries { gl.delete_query(q); }
        gpu.sort_unstable();
        wall.sort_unstable_by(f64::total_cmp);
        assert!(gpu.len() >= 32 && gpu[gpu.len()/2] > 0, "invalid GPU timer for {name}");
        eprintln!("{name:20} n={} GPU p50 {:.2} p95 {:.2} batch wall/frame {:.2} us",
            gpu.len(), gpu[gpu.len()/2] as f64 / 1e3, gpu[gpu.len()*95/100] as f64 / 1e3, wall[wall.len()/2]);
    }
}

fn gpu_transfers(gl: &glow::Context, w: u32, h: u32) {
    use crate::terminal::{Terminal, TerminalImage};
    let frame = crate::gpu::Fbo::new(gl, w, h).unwrap();
    let spare = frame.spare(gl).unwrap();
    frame.clear(gl, 0., 1., 0., 1.);
    gpu_samples(gl, "scroll copy", || {
        spare.copy_rows(gl, &frame, (0, 0, w as i32, h as i32), 20, Some((0., 0., 0.)));
    });
    gpu_samples(gl, "split scroll copy", || {
        spare.copy_rows(gl, &frame, (0, 0, w as i32 / 2, h as i32), 20, None);
    });
    gpu_samples(gl, "full blit", || frame.blit_to_screen(gl, w, h, None));
    spare.destroy(gl);
    frame.destroy(gl);

    let mut renderer = crate::gpu::ImageRenderer::new(gl).unwrap();
    for (iw, ih) in [(640, 360), (w, h)] {
        let mut term = Terminal::for_test(80, 40);
        let id = 42;
        term.images.insert(TerminalImage::new(id, iw, ih, [15, 30, 55, 255].repeat((iw * ih) as usize)));
        let mut tone = 0;
        for (label, damage) in [("cached", None), ("patch", Some([0, 0, 64, 40])), ("full", Some([0, 0, iw, ih]))] {
            gpu_samples(gl, &format!("{iw}x{ih} {label}"), || {
                if damage.is_some() {
                    tone += 1;
                    term.bench_edit(id, [0, 0, 1, 1], [tone, 30, 55, 255], damage);
                }
                renderer.sync_textures(gl, |_, _| Some(damage.is_some()));
                renderer.begin();
                renderer.draw_uv(crate::gpu::image_key(1, id), [0., 0., iw as f32, ih as f32],
                    (0., 0., 1., 1.), None);
                renderer.flush(gl, w, h, &term.images);
            });
            let pixels = read_pixels(gl, w, h);
            let offset = ((h - 1) * w * 4) as usize;
            assert_eq!(pixels[offset], if damage.is_none() { 15 } else { tone });
        }
        renderer.invalidate_all(gl);
    }
    renderer.destroy(gl);
}

fn pane_bench<const W: u32, const H: u32>(timers: bool) {
    use crate::font::{fontconfig::{FontFinder, FontMatch}, freetype::FaceSource, shaper::TextShaper, FtFont};
    use crate::{pane, pane_view};
    use std::hash::Hasher;
    let pick = |seed: &mut u32, from: &[&str]| {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        from[(*seed >> 8) as usize % from.len()].to_owned()
    };
    let kanji: Vec<String> = ('一'..='鿿').step_by(23).map(String::from).collect();
    let kana = "あいうえおかきくけこさしすせそ、。アイウエオ「」ー".chars().map(String::from);
    let japanese: Vec<_> = kanji.into_iter().chain(kana.cycle().take(900)).collect();
    let japanese: Vec<_> = japanese.iter().map(String::as_str).collect();
    let contents: &[(&str, &[&str])] = &[
        ("ascii", &["a", "b", "e", "t", "o", " ", "(", "_", "x", ";"]),
        ("ligatures", &["-> ", "=> ", "!= ", "== ", "foo ", "|> ", "a::b ", "fi "]),
        ("code", &["\x1b[35mfn \x1b[m", "\x1b[34mname\x1b[m(", "value: ", "\x1b[33m&str\x1b[m) ", "\x1b[32m// text\x1b[m ", "    "]),
        ("japanese", &japanese),
        ("mixed", &["fn ", "日本語", "の", "main() ", "テスト", "、", "ab ", "\x1b[32m説明\x1b[m"]),
        ("frames", &["┌──────────────┐", "│              │", "├──────┬───────┤", "║ ════════════ ", "╭───────╮  "]),
        ("lines", &["─", "│", "┌", "┐", "└", "┘", "├", "┤", "┼", "═", "║", "╔", "╮"]),
        ("blocks", &["▀", "▄", "█", "▌", "▐", "░", "▒", "▓", "⣿", "⡇", "⠿"]),
        ("icons", &["\u{f015} a", "\u{f07b} b", "\u{f121} c", "\u{e0b0}", "\u{e718} d", "\u{f0e7} e"]),
        ("emoji", &["😀", "😁", "🚀", "🎉", "🔥", "🐱", "🍣", "👩\u{200d}💻"]),
        ("lines under text", &["\x1b[4mgyp\x1b[m ", "\x1b[4:3mword\x1b[m ", "\x1b[9mgone\x1b[m ", "\x1b[53mover\x1b[m ", "\x1b[21mjoy\x1b[m "]),
        ("styles", &["\x1b[1mbold\x1b[m ", "\x1b[3mitalic\x1b[m ", "\x1b[2mfaint\x1b[m ", "\x1b[7minverse\x1b[m "]),
        ("accents", &["e\u{301}", "a", "n\u{303}", "か\u{3099}", "o"]),
    ];
    let egl = bench_egl();
    let _in_use = DISPLAY_USE.read().unwrap_or_else(|e| e.into_inner());
    let _current = bench_context(egl, W as i32, H as i32).unwrap();
    // SAFETY: the context of this thread stays current until the end.
    let gl = &unsafe {
        glow::Context::from_loader_function(|name| egl.get_proc_address(name).map_or(std::ptr::null(), |f| f as *const _))
    };
    if timers {
        // SAFETY: the pbuffer context is current for this benchmark.
        let renderer = unsafe { gl.get_parameter_string(glow::RENDERER) };
        eprintln!("{W}x{H} Renderer {renderer}");
        if let Ok(required) = std::env::var("BCON_EXPECT_RENDERER") {
            assert!(renderer.contains(&required), "expected {required}");
        }
        assert!(gl.supported_extensions().contains("GL_EXT_disjoint_timer_query"));
        gpu_transfers(gl, W, H);
    }
    let (mode, size) = (LcdMode::Grayscale, 16);
    let finder = FontFinder::new().unwrap();
    let load = |face: FontMatch| FtFont::load(FaceSource::File(face), size, mode, LcdFilterMode::Default, None, HintingMode::Light).unwrap();
    let name = std::env::var("BCON_BENCH_FONT").unwrap_or_else(|_| "DejaVu Sans Mono".into());
    let data = crate::font::fontconfig::resolve_font(&name).unwrap();
    let main = load(finder.find_font(&name).unwrap());
    let mut shaper = TextShaper::from_face(main.shaping_face(&data).unwrap());
    let mut atlas = LcdGlyphAtlas::new(gl, main, size, finder.find_nerd_font().map(load),
        finder.find_cjk().map(load), mode, LcdFilterMode::Default, None, false, HintingMode::Light).unwrap();
    let mut emoji_atlas = crate::font::emoji::EmojiAtlas::new(None);
    let mut renderers = crate::gpu::Renderers::new(gl, mode).unwrap();
    let (cell_w, cell_h) = (atlas.cell_width, atlas.cell_height);
    let (cols, rows) = ((W as f32 / cell_w) as usize, (H as f32 / cell_h) as usize);
    let rect = pane::PaneRect::new(0., 0., W as f32, H as f32);
    let (mut scratch, startup) = (pane_view::Scratch::default(), crate::latency::Startup::new());
    eprintln!("{name}, {cols}x{rows} cells");
    let only = std::env::var("BCON_BENCH_ONLY").ok();
    for &(name, parts) in contents.iter().filter(|(name, _)| only.as_ref().is_none_or(|only| only == name)) {
        let mut term = crate::terminal::Terminal::new(cols, rows).unwrap();
        let (mut seed, mut text) = (7, String::from("\x1b[?25l\x1b[?7l"));
        for row in 1..=rows {
            text += &format!("\x1b[{row}H");
            for _ in 0..cols { text += &pick(&mut seed, parts); }
        }
        term.test_output(text.as_bytes());
        let pane = pane::Pane::new(pane::PaneId(1), term, rect);
        let view = pane_view::View { active: true, origin: (0., 0.), shift: 0., exposed: None };
        let mut painter = pane_view::PanePainter {
            gl, curly: &mut renderers.curly, images: &mut renderers.image, shaper: Some(&mut shaper),
            ink: pane_view::Ink {
                text: &mut renderers.text, glyphs: &mut atlas, emoji: &mut renderers.emoji,
                emoji_atlas: &mut emoji_atlas, font: &data,
            },
            scratch: &mut scratch, startup: &startup,
            frame: pane_view::Frame {
                screen: (W, H), cell: (cell_w, cell_h), canvas_bg: (0., 0., 0.), split: false, full_clear: true,
                display: (0, W, H), edit: None, video: None, text_blink_visible: true, retained: None,
            },
        };
        unsafe {
            gl.viewport(0, 0, W as i32, H as i32);
            gl.clear_color(0., 0., 0., 1.);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
        painter.draw(&pane, &view);
        if timers {
            gpu_samples(gl, name, || {
                // SAFETY: clear the current pbuffer before each full redraw.
                unsafe { gl.clear(glow::COLOR_BUFFER_BIT); }
                painter.draw(&pane, &view);
            });
            continue;
        }
        let mut hash = std::hash::DefaultHasher::new();
        let pixels = read_pixels(gl, W, H);
        hash.write(&pixels);
        if let Ok(dir) = std::env::var("BCON_BENCH_SAVE") { std::fs::write(format!("{dir}/{name}.rgba"), &pixels).unwrap(); }
        let mut times: Vec<_> = (0..if only.is_some() { 3000 } else { 300 }).map(|_| {
            let start = Instant::now();
            painter.bench_build(&pane, &view);
            start.elapsed().as_nanos() as f64 / 1e3
        }).collect();
        times.sort_unstable_by(f64::total_cmp);
        eprintln!("{name:16} best {:7.1} us  median {:7.1}  pixels {:016x}", times[0], times[times.len() / 2], hash.finish());
    }
}

fn read_pixels(gl: &glow::Context, width: u32, height: u32) -> Vec<u8> {
    let mut pixels = vec![0; (width * height * 4) as usize];
    // SAFETY: the buffer holds the whole area.
    unsafe {
        gl.read_pixels(0, 0, width as i32, height as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(&mut pixels));
        assert_eq!(gl.get_error(), glow::NO_ERROR);
    }
    pixels
}
