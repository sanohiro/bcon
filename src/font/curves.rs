//! Refine curves and diagonals in small grayscale glyphs on a cache miss.
use super::freetype::FtGlyph;
use freetype::{ffi, outline::Curve, GlyphSlot, Vector};

// The curve iterator expects an explicit start point and takes two
// controls at a time. A final cubic can end at the implicit start.
fn cubic_contours(tags: &[std::ffi::c_char], ends: &[i16]) -> bool {
    let mut first = 0;
    let mut has_cubic = false;
    for &end in ends {
        let Some([start, rest @ ..]) = tags.get(first..=end as usize) else {
            return false;
        };
        if start & 3 != 1 {
            return false;
        }
        let mut controls = 0;
        for tag in rest {
            match tag & 3 {
                1 if controls != 1 => controls = 0,
                2 if controls < 2 => {
                    controls += 1;
                    has_cubic = true;
                }
                _ => return false,
            }
        }
        if controls == 1 {
            return false;
        }
        first = end as usize + 1;
    }
    has_cubic && first == tags.len()
}

/// Flatten in bitmap-local 26.6 coordinates. Wang's formula for a cubic
/// with a tolerance of one coordinate unit (1/64 px) before rounding.
/// See https://github.com/google/skia/blob/main/src/gpu/tessellate/WangsFormula.h
fn cubic(out: &mut Vec<Vector>, [p, q, r, s]: [Vector; 4]) {
    let squared = |a: Vector, b: Vector, c: Vector| {
        let dx = a.x - 2 * b.x + c.x;
        let dy = a.y - 2 * b.y + c.y;
        dx * dx + dy * dy
    };
    let d = (squared(p, q, r).max(squared(q, r, s)) as f64).sqrt();
    let n = (d * 0.75).sqrt().ceil().max(1.) as i64;
    // The 64 px extent limit bounds n to 94 and keeps the Bernstein
    // polynomial in range. Round just once at the output.
    let denom = n * n * n;
    for k in 1..n {
        let u = n - k;
        let eval = |a, b, c, d| {
            (u * u * u * a + 3 * u * k * (u * b + k * c) + k * k * k * d + denom / 2) / denom
        };
        out.push(Vector {
            x: eval(p.x, q.x, r.x, s.x),
            y: eval(p.y, q.y, r.y, s.y),
        });
    }
    out.push(s);
}

// A small ring centered at a pixel junction spreads its opening over
// four partly covered samples. Move it toward the next column center,
// staying inside the original mask and away from the base kana.
fn ring_offset(cx: i64, cy: i64, w: i64, h: i64, room: i64) -> i64 {
    let phase = |v: i64| v.rem_euclid(64);
    let edge = |v| phase(v).min(64 - phase(v));
    // Larger openings already expose the background. Limit the inner
    // bounding box to 4.25 square pixels and the phase to about 1/5 px.
    if w * h > 17 * 64 * 64 / 4 || edge(cx) > 13 || edge(cy) > 13 {
        return 0;
    }
    let dx = (32 - phase(cx)).rem_euclid(64).min(32).min(room);
    // A right bearing can limit the move before it clears the junction.
    if edge(cx + dx) >= edge(cx) + 8 {
        dx
    } else {
        0
    }
}

/// Give detached kana marks space above the base glyph. Translate only
/// the flattened contours and stay within the existing mask width.
fn lift_marks(
    ch: char,
    outline: &freetype::outline::Outline<'_>,
    points: &mut [Vector],
    ends: &[i16],
    right: i64,
    highest: i64,
    ceiling: i64,
) -> Option<i64> {
    let mut mark = None;
    unicode_normalization::char::decompose_canonical(ch, |c| match c {
        '\u{3099}' => mark = Some(false),
        '\u{309a}' => mark = Some(true),
        _ => (),
    });
    let ring = mark?;
    // CFF outlines for a short stroke and for either edge of a ring.
    // Leave rings joined to the body and unfamiliar layouts unchanged.
    let pattern: &[_] = if ring {
        &[1, 2, 2, 1, 2, 2, 1, 2, 2, 1, 2, 2]
    } else {
        &[1, 1, 2, 2, 1, 1, 2, 2]
    };
    let range = |ends: &[i16], i: usize| {
        let first = if i == 0 { 0 } else { ends[i - 1] as usize + 1 };
        first..ends[i] as usize + 1
    };
    let (max_width, max_height) = if ring {
        (5 * 64, 5 * 64)
    } else {
        (3 * 64, 4 * 64)
    };
    let mut marks = [(0, 0, 0, 0, 0); 2];
    let mut n = 0;
    let src = outline.points();
    let contours = outline.contours();
    for i in 0..contours.len() {
        let tags = &outline.tags()[range(contours, i)];
        if tags.len() != pattern.len() || !tags.iter().zip(pattern).all(|(t, k)| t & 3 == *k) {
            continue;
        }
        let part = &src[range(contours, i)];
        let x = part.iter().map(|p| p.x).max()?;
        let y = part.iter().map(|p| p.y).max()?;
        let w = x - part.iter().map(|p| p.x).min()?;
        let h = y - part.iter().map(|p| p.y).min()?;
        if x - w / 2 < right * 64 / 2 || w > max_width || h > max_height {
            continue;
        }
        *marks.get_mut(n)? = (x, y, w, h, i);
        n += 1;
    }
    // A voiced kana can have the left stroke joined to the body.
    // Require the same slanted cap on a larger contour, within 1/16 px.
    // Only the detached stroke can move, by at most half a pixel per axis.
    if n == 1 && !ring {
        let (r, t, w, h, b) = marks[0];
        let dot = &src[range(contours, b)];
        let (p, q) = (dot[0], dot[1]);
        if t != highest
            || ceiling * 64 - t < 32
            || src.iter().any(|v| v.x > r)
            || w >= h
            || p.y != t
            || q.x != r - w
            || dot[4].y != t - h
            || dot[5].x != r
            || p.x <= q.x
            || p.y <= q.y
        {
            return None;
        }
        let paired = (0..contours.len()).any(|i| {
            let body = &src[range(contours, i)];
            let tags = &outline.tags()[range(contours, i)];
            body.len() > dot.len()
                && body.windows(2).enumerate().any(|(j, cap)| {
                    tags[j] & 3 == 1
                        && tags[j + 1] & 3 == 1
                        && (64..=3 * 64).contains(&(p.x - cap[0].x))
                        && (1..=64).contains(&(p.y - cap[0].y))
                        && (p.x - q.x).abs_diff(cap[0].x - cap[1].x) <= 4
                        && (p.y - q.y).abs_diff(cap[0].y - cap[1].y) <= 4
                })
        });
        if !paired {
            return None;
        }
        let dx = (right * 64 - r).min(32);
        for p in &mut points[range(ends, b)] {
            p.x += dx;
            p.y += 32;
        }
        return Some((t + 32 + 63).div_euclid(64));
    }
    marks.sort_unstable();
    let [(x, y, w, h, a), (r, t, width, height, b)] = marks;
    // A stroke of the base glyph passes above the marks in ぐ and で.
    if n != 2 || t != highest {
        return None;
    }
    let room = ceiling * 64 - t;
    let (lift, dx, dy) = if ring {
        // A concentric pair must move as a unit to preserve its opening.
        let cx = r - width / 2;
        let cy = t - height / 2;
        if room < 64
            || width <= w
            || height <= h
            || (x - w / 2 - cx).abs() > 2
            || (y - h / 2 - cy).abs() > 2
        {
            return None;
        }
        // Leave a ring with at least a pixel of clearance alone.
        let radius = (width + height) / 4 + 64;
        let crowded = (0..contours.len()).filter(|&i| i != a && i != b).any(|i| {
            src[range(contours, i)]
                .iter()
                .any(|p| (p.x - cx).pow(2) + (p.y - cy).pow(2) < radius * radius)
        });
        if !crowded {
            return None;
        }
        let dx = ring_offset(cx, cy, w, h, right * 64 - r);
        (64, dx, 64)
    } else {
        // The base kana can also have a contour with the same tags.
        // Require a pair of strokes of equal size within a quarter pixel.
        if room < 32
            || w.abs_diff(width) > 16
            || h.abs_diff(height) > 16
            || !(64..=3 * 64).contains(&(r - x))
            || !(1..=64).contains(&(t - y))
        {
            return None;
        }
        let dx = (right * 64 - r).min(32);
        let dy = room.min(80);
        // If the outer dot is already against both edges, leave some
        // vertical separation instead of crowding it with the inner dot.
        let lift = if dx < 8 && dy < 64 {
            dy - 32
        } else {
            dy.min(64)
        };
        (lift, dx, dy)
    };
    for (i, x, y) in [(a, if ring { dx } else { 0 }, lift), (b, dx, dy)] {
        for p in &mut points[range(ends, i)] {
            p.x += x;
            p.y += y;
        }
    }
    Some((t + dy + 63).div_euclid(64))
}

fn valid_ends(ends: &[i16], n: usize) -> bool {
    ends.first().is_some_and(|&end| end >= 0)
        && ends.windows(2).all(|pair| pair[0] < pair[1])
        && ends.last().is_some_and(|&end| end as usize + 1 == n)
}

// Let FreeType start a TrueType contour on a control point and
// insert implicit midpoints, including one across the seam.
fn quadratic_contours(tags: &[std::ffi::c_char]) -> bool {
    tags.iter().all(|t| t & 2 == 0) && tags.iter().any(|t| t & 1 == 0)
}

// Each contour closes on its own first point. A jump between separate
// contours does not make an axis-aligned glyph diagonal.
fn has_diagonal(points: &[Vector], ends: &[i16]) -> bool {
    if !valid_ends(ends, points.len()) {
        return false;
    }
    let mut first = 0;
    for &end in ends {
        let contour = &points[first..=end as usize];
        let mut prev = &points[end as usize];
        for p in contour {
            if p.x != prev.x && p.y != prev.y {
                return true;
            }
            prev = p;
        }
        first = end as usize + 1;
    }
    false
}

pub(super) fn render_path(
    slot: &GlyphSlot,
    points: &mut [Vector],
    tags: &mut [std::ffi::c_char],
    ends: &mut [i16],
    width: i32,
    height: i32,
) -> Option<Vec<u8>> {
    if points.len() != tags.len()
        || !valid_ends(ends, points.len())
        || !(1..=256).contains(&width)
        || !(1..=256).contains(&height)
    {
        return None;
    }
    let mut bitmap = vec![0; (width * height) as usize];
    let mut path = ffi::FT_Outline {
        n_points: points.len().try_into().ok()?,
        n_contours: ends.len().try_into().ok()?,
        tags: tags.as_mut_ptr(),
        points: points.as_mut_ptr(),
        contours: ends.as_mut_ptr(),
        flags: slot.raw().outline.flags & !ffi::FT_OUTLINE_OWNER,
    };
    let target = ffi::FT_Bitmap {
        rows: height,
        width,
        pitch: width,
        buffer: bitmap.as_mut_ptr(),
        num_grays: 256,
        pixel_mode: ffi::FT_PIXEL_MODE_GRAY as _,
        palette_mode: 0,
        palette: std::ptr::null_mut(),
    };
    // SAFETY: Both paths supply one tag per point, increasing contour
    // ends that cover the points, and a bounded positive width and height.
    // The four buffers and library live through this synchronous call.
    if unsafe { ffi::FT_Outline_Get_Bitmap(slot.raw().library, &mut path, &target) } != 0 {
        return None;
    }
    Some(bitmap)
}

fn average_4x(high: &[u8], width: usize) -> Vec<u8> {
    let stride = width * 4;
    let mut bitmap = Vec::with_capacity(high.len() / 16);
    for rows in high.chunks_exact(4 * stride) {
        for x in (0..stride).step_by(4) {
            let sum: u16 = rows
                .chunks_exact(stride)
                .flat_map(|row| &row[x..x + 4])
                .map(|&v| u16::from(v))
                .sum();
            bitmap.push(((sum + 8) / 16) as u8);
        }
    }
    bitmap
}

/// Extra context for CJK stroke adjustments and kana mark placement.
pub(super) struct Cjk {
    pub ch: char,
    pub ascent: i32,
    pub full_em: bool,
}

/// Leave the hinted slot intact so FreeType can handle any unsupported outline.
pub(super) fn rasterize(slot: &GlyphSlot, cjk: Option<Cjk>) -> Option<FtGlyph> {
    let outline = slot.outline()?;
    let raw = &slot.raw().outline;
    // The normal FreeType renderer already oversamples overlapping
    // contours. FT_Outline_Get_Bitmap at 1x can darken their joins.
    // This flag from ftimage.h is missing in our freetype-sys bindings.
    const FT_OUTLINE_OVERLAP: i32 = 0x40;
    if cjk.is_none() && raw.flags & FT_OUTLINE_OVERLAP != 0 {
        return None;
    }
    if !(1..=2048).contains(&raw.n_points) || !(1..=raw.n_points).contains(&raw.n_contours) {
        return None;
    }
    let quadratic = quadratic_contours(outline.tags());
    let polygon = cjk.is_none() && outline.tags().iter().all(|t| t & 3 == 1);
    if polygon {
        // Keep orthogonal shapes on FreeType's native path.
        if !has_diagonal(outline.points(), outline.contours()) {
            return None;
        }
    } else if !quadratic && !cubic_contours(outline.tags(), outline.contours()) {
        return None;
    }

    // Match FreeType's whole-pixel control box, including negative bearings.
    let pts = outline.points();
    let left = pts.iter().map(|p| p.x).min()?.div_euclid(64);
    let right = pts
        .iter()
        .map(|p| p.x)
        .max()?
        .checked_add(63)?
        .div_euclid(64);
    let bottom = pts.iter().map(|p| p.y).min()?.div_euclid(64);
    let highest = pts.iter().map(|p| p.y).max()?;
    let mut top = highest.checked_add(63)?.div_euclid(64);
    if left < -32 || bottom < -32 || right > 32 || top > 32 || left == right || bottom == top {
        return None;
    }
    let local = |p: Vector| Vector {
        x: p.x - left * 64,
        y: p.y - bottom * 64,
    };
    let width = (right - left) as i32;
    let glyph = |bitmap, top: i64| FtGlyph {
        curve_tone: true,
        bitmap,
        width: width as u32,
        height: (top - bottom) as u32,
        bearing_x: left as i32,
        bearing_y: top as i32,
        advance: (slot.metrics().horiAdvance >> 6) as f32,
    };
    let kana = cjk
        .as_ref()
        .is_some_and(|ctx| matches!(ctx.ch, 'ぁ'..='ゖ' | 'ァ'..='ヺ'));
    if quadratic || cjk.is_none() {
        // Enlarge curves after hinting so stem placement and phase are
        // unchanged. Polygons already have accurate edge coverage at 1x.
        let scale = if polygon { 1 } else { 4 };
        let mut points: Vec<_> = pts
            .iter()
            .map(|&p| {
                let v = local(p);
                Vector {
                    x: v.x * i64::from(scale),
                    y: v.y * i64::from(scale),
                }
            })
            .collect();
        let mut bitmap = render_path(
            slot,
            &mut points,
            &mut outline.tags().to_vec(),
            &mut outline.contours().to_vec(),
            scale * width,
            scale * (top - bottom) as i32,
        )?;
        if polygon {
            // Reuse the kana diagonal correction without its turn and
            // corner adjustments, which can darken straight stroke tips.
            let src = bitmap.clone();
            adjust_diagonals(&src, &mut bitmap, width as usize, true);
        } else {
            bitmap = average_4x(&bitmap, width as usize);
            if kana {
                let src = bitmap.clone();
                balance_arcs(&src, &mut bitmap, width as usize);
            }
        }
        return Some(glyph(bitmap, top));
    }
    let Cjk {
        ch,
        ascent,
        full_em,
    } = cjk?;
    let mut points = Vec::with_capacity(pts.len() * 2);
    let mut ends = Vec::with_capacity(raw.n_contours as usize);
    for contour in outline.contours_iter() {
        points.push(local(*contour.start()));
        for segment in contour {
            match segment {
                Curve::Line(p) => points.push(local(p)),
                Curve::Bezier3(q, r, s) => {
                    let p = *points.last()?;
                    cubic(&mut points, [p, local(q), local(r), local(s)]);
                }
                Curve::Bezier2(..) => return None,
            }
        }
        // FreeType closes each contour implicitly.
        points.pop();
        ends.push(i16::try_from(points.len().checked_sub(1)?).ok()?);
    }

    if kana && full_em {
        let ceiling = (top + 1).min(i64::from(ascent)).min(32);
        if let Some(raised) = lift_marks(ch, &outline, &mut points, &ends, right, highest, ceiling)
        {
            top = raised;
        }
    }
    let height = (top - bottom) as i32;
    let mut tags = vec![1; points.len()];
    let mut bitmap = render_path(slot, &mut points, &mut tags, &mut ends, width, height)?;
    even_strokes(&mut bitmap, width as usize, kana);
    if !kana {
        separate_verticals(&mut bitmap, width as usize);
    }
    Some(glyph(bitmap, top))
}

// Work from the weaker edge to the stronger one, independent of orientation.
// The nearly solid middle sample stays fixed.
fn stroke_edges(weak: u8, strong: u8, peak: u8, balance: bool) -> (u8, u8) {
    let edges = weak.saturating_add(strong);
    let gain = (peak - 224) / 3;
    // A light edge can fall below the contrast cutoff. Taper the extra
    // lift out by 32/255. Stop lifting when the edges total 128/255.
    let extra = (32u8.saturating_sub(weak) / 2).min(gain / 2);
    let lift = (gain + extra)
        .min(128u8.saturating_sub(edges) / 2)
        .min(weak);
    let (lo, hi) = (weak + lift, strong + lift);
    if !balance {
        return (lo, hi);
    }

    // A curve passing close to a pixel center can still look pinched.
    // Taper off at tips and at wider strokes. With only one covered
    // edge, reinforce that edge alone and leave the blank side empty.
    let thin = (peak - 224)
        .min(20)
        .min(edges.saturating_sub(32))
        .min(88u8.saturating_sub(edges))
        / 2;
    if weak == 0 {
        return (0, strong + thin);
    }
    let both = (thin / 3).min(weak - lift);

    // The contrast curve pulls the visible center toward the stronger
    // edge. Transfer at most 10/255 back, keeping the donor above the
    // cutoff. The empirical ceiling falls as the donor darkens to avoid
    // overcorrecting light text on black.
    let ceiling = 64 - hi / 5;
    let transfer = ceiling
        .saturating_sub(lo)
        .min((hi - lo) / 8)
        .min(peak - 224)
        .min(10)
        .min(lo.saturating_sub(10))
        .min(hi.saturating_sub(24))
        .min(192u8.saturating_sub(hi));
    // Bringing the weak edge above the cutoff can also increase the
    // apparent weight. Ease back the larger symmetric lifts in that case.
    let trim = (transfer / 2).min(lift.saturating_sub(7));
    (lo + both + transfer - trim, hi + both - transfer - trim)
}

fn even_strokes(pixels: &mut [u8], width: usize, kana: bool) {
    let mut src = pixels.to_vec();
    adjust_diagonals(&src, pixels, width, kana);
    if kana {
        restore_corners(&src, pixels, width);
        // Compare the edges after the diagonal corrections. Reuse the
        // scratch mask so neither scan direction affects the result.
        src.copy_from_slice(pixels);
        even_turns(&src, pixels, width);
        src.copy_from_slice(pixels);
        balance_arcs(&src, pixels, width);
    }
}

fn adjust_diagonals(src: &[u8], pixels: &mut [u8], width: usize, balance: bool) {
    let height = src.len() / width;
    for (i, &peak) in src.iter().enumerate() {
        if peak <= 224 {
            continue;
        }
        let (x, y) = (i % width, i / width);
        if x == 0 || x + 1 == width || y == 0 || y + 1 == height {
            continue;
        }
        // The stronger pair of diagonally opposite samples must describe
        // a stroke through this pixel. Skip straight runs and corners.
        let (nw, ne, sw, se) = (
            src[i - width - 1],
            src[i - width + 1],
            src[i + width - 1],
            src[i + width + 1],
        );
        if nw.min(se) <= ne.max(sw) && ne.min(sw) <= nw.max(se) {
            continue;
        }
        for (step, pos, limit) in [(1, x, width), (width, y, height)] {
            let (l, r) = (src[i - step], src[i + step]);
            if l.max(r) >= 192 || (!balance && (l.saturating_add(r) >= 128 || l == 0 || r == 0)) {
                continue;
            }
            // Preserve gaps next to another stroke.
            if (pos >= 2 && src[i - 2 * step] > l) || (pos + 2 < limit && src[i + 2 * step] > r) {
                continue;
            }
            let (lo, hi) = stroke_edges(l.min(r), l.max(r), peak, balance);
            let (a, b) = if l <= r { (lo, hi) } else { (hi, lo) };
            // At a bend, keep the higher of two proposed corrections.
            // Ignore unchanged samples so either axis can reduce coverage.
            for (j, value) in [(i - step, a), (i + step, b)] {
                if value != src[j] {
                    pixels[j] = if pixels[j] == src[j] {
                        value
                    } else {
                        pixels[j].max(value)
                    };
                }
            }
        }
    }
}

// A thin corner of a curve can disappear under the contrast cutoff.
// Require a solid diagonal on the inside and three blank samples on
// the outside. A bend can touch the edge of the mask, as in つ.
fn restore_corners(src: &[u8], pixels: &mut [u8], width: usize) {
    let height = src.len() / width;
    for (i, &v) in src.iter().enumerate() {
        if !(8..=36).contains(&v) {
            continue;
        }
        let at = |dx: isize, dy: isize| {
            let x = (i % width).wrapping_add_signed(dx);
            let y = (i / width).wrapping_add_signed(dy);
            if x < width && y < height {
                src[y * width + x]
            } else {
                0
            }
        };
        let dx = if at(1, 0) != 0 { 1 } else { -1 };
        let dy = if at(0, 1) != 0 { 1 } else { -1 };
        let (a, b) = (at(dx, 0), at(0, dy));
        if a.min(b) < 72
            || u16::from(a) + u16::from(b) < 288
            || at(dx, dy) < 176
            || at(-dx, 0) != 0
            || at(0, -dy) != 0
            || at(-dx, -dy) != 0
            || at(dx, -dy).max(at(-dx, dy)) > 208
        {
            continue;
        }
        // Approximate the inverse of the default contrast ramp near
        // its cutoff. Keep any stronger diagonal correction.
        pixels[i] = pixels[i].max(23 + 2 * v / 5);
    }
}

// A nearly horizontal or vertical arc can lose weight at its apex.
// Compare the visible edges of three consecutive cross sections.
fn even_turns(src: &[u8], pixels: &mut [u8], width: usize) {
    let height = src.len() / width;
    let ink = |a: u8, b: u8| a.saturating_sub(24).saturating_add(b.saturating_sub(24));
    for (i, &peak) in src.iter().enumerate() {
        if peak <= 224 {
            continue;
        }
        let (x, y) = (i % width, i / width);
        if x == 0 || y == 0 || x + 1 == width || y + 1 == height {
            continue;
        }
        for (step, along, pos, limit) in [(width, 1, y, height), (1, width, x, width)] {
            let edges = |j: usize| (src[j - step], src[j + step]);
            let (l, r) = edges(i);
            if l.min(r) >= 24 || !(4..96).contains(&l.max(r)) {
                continue;
            }
            // Follow one continuous stroke. Stay out of gaps and joins.
            let (a, b) = edges(i - along);
            let (c, d) = edges(i + along);
            if !(208..=peak).contains(&src[i - along])
                || !(208..=peak).contains(&src[i + along])
                || a.max(b).max(c).max(d) > 160
                || (pos >= 2 && src[i - 2 * step] > l)
                || (pos + 2 < limit && src[i + 2 * step] > r)
            {
                continue;
            }
            let lift = ink(a, b)
                .min(ink(c, d))
                .saturating_sub(ink(l, r))
                .min(peak - 224)
                .min(16);
            if lift == 0 {
                continue;
            }
            // At a tight turn both partial edges can disappear under
            // the contrast cutoff. Restore the edge visible on both
            // flanks. On a steep bend share some lift with the outside
            // to keep the stroke center on the curve.
            if l.max(r) <= 24 {
                let (inner, outer, flank) = if a.min(c) > b.max(d) {
                    (i - step, i + step, a.min(c))
                } else if b.min(d) > a.max(c) {
                    (i + step, i - step, b.min(d))
                } else {
                    continue;
                };
                if flank >= 32 && src[inner] >= 4 {
                    pixels[inner] = pixels[inner].max(24 + lift.min(12).min(2 * src[inner]));
                    let extra = flank.saturating_sub(48).min(lift / 2).min(src[outer]);
                    pixels[outer] = pixels[outer].max(src[outer] + extra);
                }
                continue;
            }
            // Share the lift when a faint edge continues into a neighbor.
            // Raising just the strong edge pushes the center off the arc.
            let (weak, strong, neighbor) = if l < r {
                (i - step, i + step, a.max(c))
            } else {
                (i + step, i - step, b.max(d))
            };
            if src[weak] != 0 && neighbor >= 24 {
                pixels[weak] = pixels[weak].max(24 + src[weak].min(lift).min(10));
                pixels[strong] = pixels[strong].max(src[strong] + lift / 2);
            } else {
                pixels[strong] = pixels[strong].max(src[strong] + lift);
            }
        }
    }
}

// Estimate contrast on white and on pure black at the default tone.
// Piecewise linear envelopes of the two grayscale ramps keep this
// comparison in integer mask units. Neither is used for final blending.
fn arc_weight(samples: [i32; 3]) -> (i32, i32) {
    let light = |x: i32| {
        ((5 * x - 118) / 2)
            .min((3 * x - 43) / 2)
            .min(x + 10)
            .min((2 * x + 163) / 3)
            .clamp(0, 211)
    };
    let dark = |x: i32| {
        (7 * (x - 24) + 4)
            .min(3 * x - 46)
            .min(2 * x - 9)
            .min(x + 51)
            .min((2 * x + 300) / 3)
            .clamp(0, 255)
    };
    (
        samples.map(light).iter().sum(),
        samples.map(dark).iter().sum(),
    )
}

// Compare either one central section (a == b) or two. Both shoulders
// must bend toward the same side and look heavier in both polarities.
fn arc_gain(left: [i32; 3], a: [i32; 3], b: [i32; 3], right: [i32; 3]) -> i32 {
    let tilt = |p: [i32; 3]| p[0] - p[2];
    let bend = (tilt(left).min(tilt(right)) - tilt(a).max(tilt(b)))
        .max(tilt(a).min(tilt(b)) - tilt(left).max(tilt(right)));
    if bend < 12 {
        return 0;
    }
    // Reject tapering tips and changes of stroke weight.
    let ink = |p: [i32; 3]| p.iter().sum::<i32>();
    if ink(a).min(ink(b)) + 48 < ink(left).min(ink(right)) {
        return 0;
    }
    let (l, r) = (arc_weight(left), arc_weight(right));
    let (p, q) = (arc_weight(a), arc_weight(b));
    if p.0.abs_diff(q.0) > 24 || p.1.abs_diff(q.1) > 48 {
        return 0;
    }
    bend.min(l.0.min(r.0) - p.0.max(q.0))
        .min(l.1.min(r.1) - p.1.max(q.1))
}

// Share the lift between covered edges. A sample below the contrast
// cutoff needs a larger deficit to justify making it visible.
fn arc_edge(v: u8, opposite: u8, gain: i32) -> u8 {
    let share = if opposite >= 8 { gain / 2 } else { gain };
    if v < 8 || (v < 24 && share < 22) {
        return v;
    }
    // The ramp is steepest just past the cutoff.
    let cost = match v {
        0..=31 => 6,
        32..=44 => 4,
        _ => 2,
    };
    let lift = (share / cost).min(9) as u8;
    if lift == 0 {
        v
    } else {
        v.max(24) + lift
    }
}

// A diagonal section can lose one faint edge at the contrast cutoff.
// Follow that edge from a visible neighbor into a gap while the opposite
// edge gets stronger. Reject a taper or join, including a nearby stroke.
fn crossing(a: [i32; 3], b: [i32; 3], strong: usize, level: i32) -> bool {
    if a[1].min(b[1]) < 96 || a.iter().sum::<i32>().min(b.iter().sum()) < 224 {
        return false;
    }
    let weak = 2 - strong;
    let follows = |l: [i32; 3], r: [i32; 3]| {
        l[weak] >= 48 && r[weak] <= 16 && l[strong] + 32 <= level && r[strong] >= level + 16
    };
    follows(a, b) || follows(b, a)
}

// A turn can straddle two pixels. Detect the reversal in edge balance
// across the apex, without assuming that every shoulder needs more ink.
fn balance_arcs(src: &[u8], pixels: &mut [u8], width: usize) {
    let height = src.len() / width;
    for (i, &peak) in src.iter().enumerate() {
        if peak < 208 {
            continue;
        }
        let (x, y) = (i % width, i / width);
        if x == 0 || y == 0 || x + 1 == width || y + 1 == height {
            continue;
        }
        for (along, step, pos, len, cross, limit) in [
            (1, width, x, width, y, height),
            (width, 1, y, height, x, width),
        ] {
            let sample = |j| [src[j - step], src[j], src[j + step]].map(i32::from);
            let isolated = |j: usize, max| {
                (cross < 2 || src[j - 2 * step] <= max)
                    && (cross + 2 >= limit || src[j + 2 * step] <= max)
            };
            let center = sample(i);
            let strong = if center[0] > center[2] { 0 } else { 2 };
            let level = center[strong];
            if (5..=23).contains(&center[2 - strong])
                && (72..=128).contains(&level)
                && isolated(i, 24)
                && isolated(i - along, 24)
                && isolated(i + along, 24)
                && crossing(sample(i - along), sample(i + along), strong, level)
            {
                // Near the default cutoff, 28/255 restores about ten
                // displayed levels on white. Take those from the other
                // side to keep the apparent weight nearly unchanged.
                let (a, b) = if strong == 0 {
                    (i - step, i + step)
                } else {
                    (i + step, i - step)
                };
                pixels[b] = pixels[b].max(28);
                if pixels[a] == src[a] {
                    pixels[a] -= 10;
                }
            }
            if peak <= 224 || center[0].max(center[2]) > 112 || !isolated(i, 0) {
                continue;
            }
            for n in 1..=2 {
                if pos + n >= len {
                    break;
                }
                let j = i + (n - 1) * along;
                let other = sample(j);
                if other[1] <= 224 || other[0].max(other[2]) > 112 || !isolated(j, 0) {
                    continue;
                }
                let (a, b) = (i - along, j + along);
                let (left, right) = (sample(a), sample(b));
                if left[1].min(right[1]) < 168
                    || left[0].max(left[2]).max(right[0]).max(right[2]) > 170
                    || !isolated(a, 32)
                    || !isolated(b, 32)
                {
                    continue;
                }
                let gain = arc_gain(left, center, other, right);
                if gain < 4 {
                    continue;
                }
                for k in (i..=j).step_by(along) {
                    for (e, f) in [(k - step, k + step), (k + step, k - step)] {
                        let lift = arc_edge(src[e], src[f], gain);
                        if lift != src[e] {
                            pixels[e] = pixels[e].max(lift);
                        }
                    }
                }
            }
        }
    }
}

// Two thin uprights can merge into a four-column grey band. Require
// similar coverage on consecutive rows and blank columns on both sides.
fn separate_verticals(pixels: &mut [u8], width: usize) {
    if width < 4 || pixels.len() / width < 2 {
        return;
    }
    // A stem is roughly one pixel of coverage spread over two columns.
    // These bounds imply outer = 88..208 and inner = 56..176. Even after
    // the largest transfer, every sample stays above the default cutoff
    // of 23, so a four-column group cannot overlap one already processed.
    let stem = |outer: i16, inner: i16| {
        (208..=320).contains(&(outer + inner)) && (-32..=96).contains(&(outer - inner))
    };
    for x in 0..=width - 4 {
        let mut previous: Option<&mut [u8; 4]> = None;
        let mut above = false;
        // Delay edits by one row to compare unmodified samples. The final
        // empty row flushes any pair that touches the bottom of the mask.
        for row in pixels.chunks_exact_mut(width).map(Some).chain([None]) {
            let current = row.and_then(|r| {
                if !(88..=208).contains(&r[x])
                    || (x > 0 && r[x - 1] > 23)
                    || (x + 4 < width && r[x + 4] > 23)
                {
                    return None;
                }
                let p: &mut [u8; 4] = (&mut r[x..x + 4]).try_into().unwrap();
                let [a, b, c, d] = p.map(i16::from);
                (stem(a, b) && stem(d, c)).then_some(p)
            });
            let mut below = false;
            if let Some(p) = previous {
                below = current
                    .as_ref()
                    .is_some_and(|q| (0..4).all(|i| p[i].abs_diff(q[i]) <= 24));
                if above || below {
                    // Aim for an outer-to-inner difference of 80 per stem.
                    // Transferring t from each inner sample to the outer
                    // one adds 4t to the combined difference. Limit the
                    // transfer to 24/255, including at both ends of a run.
                    let [a, b, c, d] = p.map(i16::from);
                    let t = ((160 + b + c - a - d) / 4).clamp(0, 24) as u8;
                    *p = [p[0] + t, p[1] - t, p[2] - t, p[3] + t];
                }
            }
            previous = current;
            above = below;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_small_rings_only_when_both_axes_straddle_pixels() {
        assert_eq!(ring_offset(60, 63, 123, 128, 25), 25);
        assert_eq!(ring_offset(55, 63, 116, 128, 38), 32);
        assert_eq!(ring_offset(12, 63, 116, 128, 48), 20);
        // Too little room to move away from the junction.
        assert_eq!(ring_offset(55, 63, 116, 128, 16), 0);
        // The center is already clear or the opening is large.
        assert_eq!(ring_offset(32, 63, 116, 128, 38), 0);
        assert_eq!(ring_offset(12, 32, 116, 128, 38), 0);
        assert_eq!(ring_offset(12, 63, 144, 144, 38), 0);
    }

    #[test]
    fn accept_implicit_quadratic_starts_but_reject_mixed_or_broken_paths() {
        assert!(valid_ends(&[1, 4], 5));
        assert!(quadratic_contours(&[0, 0, 0, 0]));
        assert!(quadratic_contours(&[0, 5, 1, 0, 1]));
        assert!(quadratic_contours(&[1, 0, 0, 1]));
        assert!(!quadratic_contours(&[1, 1, 1]));
        for tag in [2, 3] {
            assert!(!quadratic_contours(&[0, 1, tag]));
        }
        for ends in [&[1, 1, 3][..], &[-1, 3], &[2, 1, 3], &[2], &[4], &[]] {
            assert!(!valid_ends(ends, 4));
        }
    }

    #[test]
    fn check_polygon_diagonals_including_the_closing_segment() {
        let points = [
            (0, 0),
            (2, 0),
            (2, 1),
            (0, 1),
            (3, 3),
            (5, 3),
            (5, 4),
            (3, 4),
        ]
        .map(|(x, y)| Vector { x, y });
        assert!(!has_diagonal(&points, &[3, 7]));
        assert!(has_diagonal(&points[..7], &[3, 6]));
        assert!(!has_diagonal(&points, &[3, 8]));
    }

    #[test]
    fn balance_an_isolated_diagonal_without_changing_its_tips() {
        // Three rows from a slash with one edge near the contrast cutoff.
        let src = [0, 153, 224, 25, 248, 107, 140, 233, 9];
        let mut dst = src;
        adjust_diagonals(&src, &mut dst, 3, true);
        assert_eq!(dst, [0, 153, 224, 35, 248, 97, 140, 233, 9]);
    }

    #[test]
    fn average_each_pixel_without_spreading_ink_to_its_neighbors() {
        let mut high = [0; 64];
        for row in high.chunks_exact_mut(8).take(4) {
            row[..4].fill(255);
        }
        high[4] = 8;
        high[32] = 7;
        high[63] = 255;
        assert_eq!(average_4x(&high, 2), [255, 1, 0, 16]);
    }

    #[test]
    fn require_complete_cubic_segments_within_each_contour() {
        assert!(cubic_contours(&[1, 1, 1, 2, 2], &[1, 4]));
        assert!(cubic_contours(&[5, 2, 2, 1, 1], &[4]));
        for tags in [
            &[1, 2, 1][..],
            &[1, 2, 2, 2],
            &[1, 2],
            &[2, 2, 1],
            &[1, 2, 2, 3],
            &[1, 0, 1],
            &[1, 1],
        ] {
            assert!(!cubic_contours(tags, &[tags.len() as i16 - 1]));
        }
        for ends in [&[1, 3][..], &[2], &[4], &[-1, 3], &[2, 2, 3]] {
            assert!(!cubic_contours(&[1, 2, 2, 1], ends));
        }
    }

    #[test]
    fn cubic_matches_a_symmetric_arch_and_preserves_its_endpoint() {
        let origin = Vector { x: 0, y: 0 };
        let right = Vector { x: 1024, y: 0 };
        let mut path = vec![origin];
        cubic(
            &mut path,
            [
                origin,
                Vector { x: 0, y: 1024 },
                Vector { x: 1024, y: 1024 },
                right,
            ],
        );
        assert_eq!(path.last(), Some(&right));
        assert!(path.windows(2).all(|pair| pair[0].x <= pair[1].x));
        let n = path.len() - 1;
        for (i, p) in path.iter().enumerate() {
            let t = i as f64 / n as f64;
            assert!((p.y as f64 - 3072. * t * (1. - t)).abs() <= 0.5);
            assert_eq!(p.x + path[n - i].x, 1024);
        }
        assert!(path.iter().any(|p| p.y >= 767));
        path.clear();
        cubic(&mut path, [right; 4]);
        assert_eq!(path, [right]);
    }

    #[test]
    fn taper_the_lift_on_an_off_center_curve() {
        // A slice through the upper right of の. One edge is below
        // the default contrast cutoff and the other is clearly visible.
        let mut arc = [122, 234, 7, 17, 251, 73, 0, 214, 120];
        let mut kana = arc;
        even_strokes(&mut arc, 3, false);
        assert_eq!(arc, [122, 234, 7, 30, 251, 86, 0, 214, 120]);
        even_strokes(&mut kana, 3, true);
        assert_eq!(kana, [122, 234, 7, 34, 251, 76, 0, 214, 120]);
        let mut faint = [122, 234, 7, 2, 255, 73, 0, 214, 120];
        even_strokes(&mut faint, 3, false);
        assert_eq!(faint, [122, 234, 7, 4, 255, 75, 0, 214, 120]);
    }

    #[test]
    fn balance_kana_edges_across_both_axes() {
        // Right sweep of ヴ. The edge sum is already high enough.
        let original = [0, 171, 200, 29, 250, 106, 175, 228, 9];
        let mut han = original;
        even_strokes(&mut han, 3, false);
        assert_eq!(han, original);
        let mut kana = original;
        even_strokes(&mut kana, 3, true);
        // The middle row keeps its sum. The exposed lower right corner
        // also regains a faint edge above the cutoff.
        assert_eq!(kana, [0, 171, 200, 38, 250, 97, 175, 228, 26]);
        let transpose = |a: [u8; 9]| std::array::from_fn(|i| a[i % 3 * 3 + i / 3]);
        let mut turned: [u8; 9] = transpose(original);
        even_strokes(&mut turned, 3, true);
        assert_eq!(turned, transpose(kana));
        let mut reversed = original;
        reversed.reverse();
        even_strokes(&mut reversed, 3, true);
        reversed.reverse();
        assert_eq!(reversed, kana);

        // Only the exposed corners change. The gap and its neighbor
        // must retain their original coverage, without any transfer.
        let gap = [0, 171, 200, 0, 29, 250, 106, 160, 175, 228, 9, 0];
        let mut adjacent = gap;
        even_strokes(&mut adjacent, 4, true);
        assert_eq!(
            adjacent,
            [0, 171, 200, 0, 34, 250, 106, 160, 175, 228, 26, 0]
        );
    }

    #[test]
    fn keep_thin_kana_turns_visible_without_filling_blank_edges() {
        // Two successive rows through the left stroke of ぼ.
        let mut stroke = [0, 241, 74, 25, 255, 27, 62, 244, 0, 95, 210, 0];
        even_strokes(&mut stroke, 3, true);
        assert_eq!(stroke, [0, 241, 74, 41, 255, 43, 72, 244, 0, 95, 210, 0]);
        assert_eq!(stroke_edges(0, 20, 255, true), (0, 20));
        assert_eq!(stroke_edges(0, 128, 255, true), (0, 128));
        assert_eq!(stroke_edges(23, 24, 225, true), (23, 24));
    }

    #[test]
    fn restore_the_edge_of_a_turn_only_on_an_exposed_corner() {
        // At the right edge of つ the faint sample touches the mask boundary.
        let mut edge = [254, 88, 238, 14, 83, 0];
        even_strokes(&mut edge, 2, true);
        assert_eq!(edge, [254, 88, 238, 28, 83, 0]);
        let mut reversed = [0, 83, 14, 238, 88, 254];
        even_strokes(&mut reversed, 2, true);
        reversed.reverse();
        assert_eq!(reversed, edge);

        let gap = [254, 88, 0, 238, 14, 165, 83, 0, 0];
        let mut crowded = gap;
        even_strokes(&mut crowded, 3, true);
        assert_eq!(crowded, gap);
    }

    #[test]
    fn balance_a_two_pixel_turn_without_touching_its_shoulders() {
        // Bottom of ひ. A single-column comparison misses the dip.
        let src = [66, 31, 35, 90, 255, 255, 255, 252, 47, 79, 72, 34];
        let mut dst = src;
        balance_arcs(&src, &mut dst, 4);
        assert_eq!(dst, [66, 32, 36, 90, 255, 255, 255, 252, 47, 82, 75, 34]);
        let rotate = |a: [u8; 12]| std::array::from_fn::<_, 12, _>(|i| a[(2 - i % 3) * 4 + i / 3]);
        let mut turned = rotate(src);
        balance_arcs(&rotate(src), &mut turned, 3);
        assert_eq!(turned, rotate(dst));
        let mut adjacent = [0; 16];
        adjacent[..12].copy_from_slice(&src);
        adjacent[13] = 140;
        let mut crowded = adjacent;
        balance_arcs(&adjacent, &mut crowded, 4);
        assert_eq!(crowded, adjacent);
    }

    #[test]
    fn leave_straight_strokes_and_turns_with_enough_reverse_contrast_alone() {
        for src in [
            [44, 32, 32, 44, 255, 255, 255, 255, 44, 32, 32, 44],
            [19, 30, 28, 16, 255, 255, 255, 255, 53, 39, 39, 51],
        ] {
            let mut dst = src;
            balance_arcs(&src, &mut dst, 4);
            assert_eq!(dst, src);
        }
    }

    #[test]
    fn even_the_apex_of_an_arc_without_extending_its_outline() {
        // The top of つ. The two flanks are already reinforced by the
        // diagonal pass when we compare them to the center column.
        let arc = [
            0, 22, 44, 34, 1, 234, 255, 255, 255, 233, 78, 30, 4, 20, 105,
        ];
        let mut kana = arc;
        even_strokes(&mut kana, 5, true);
        assert_eq!(&kana[1..4], &[41, 57, 51]);
        assert_eq!(&kana[11..14], &[47, 32, 39]);
        let mut han = arc;
        even_strokes(&mut han, 5, false);
        assert_eq!((han[2], han[12]), (48, 8));

        // The upper edge of ら is empty. Only its lower edge may change.
        let mut top = [0, 0, 0, 237, 252, 230, 51, 36, 74];
        even_strokes(&mut top, 3, true);
        assert_eq!(top, [0, 0, 0, 237, 252, 230, 51, 51, 74]);
    }

    #[test]
    fn center_a_faint_edge_on_the_slope_of_a_kana_curve() {
        // The lower sweep of つ. The middle section loses one edge on
        // white, pulling the visible stroke towards the opposite side.
        let src = [60, 255, 52, 100, 248, 5, 171, 188, 0];
        let expected = [60, 255, 52, 90, 248, 28, 171, 188, 0];
        let transpose = |a: [u8; 9]| std::array::from_fn::<_, 9, _>(|i| a[i % 3 * 3 + i / 3]);
        for (mut input, mut result) in [(src, expected), (transpose(src), transpose(expected))] {
            for _ in 0..2 {
                let mut pixels = input;
                balance_arcs(&input, &mut pixels, 3);
                assert_eq!(pixels, result);
                input.reverse();
                result.reverse();
            }
        }
    }

    #[test]
    fn leave_blank_edges_tapers_and_nearby_strokes_alone() {
        for mut sample in [
            [60, 255, 52, 100, 248, 0, 171, 188, 0],
            [60, 96, 52, 100, 248, 5, 171, 188, 0],
            [60, 255, 52, 100, 248, 5, 80, 188, 0],
        ] {
            let original = sample;
            balance_arcs(&original, &mut sample, 3);
            assert_eq!(sample, original);
        }
        let gap = [60, 255, 52, 140, 100, 248, 5, 0, 171, 188, 0, 0];
        let mut pixels = gap;
        balance_arcs(&gap, &mut pixels, 4);
        assert_eq!(pixels, gap);
    }

    #[test]
    fn recover_a_turn_with_both_edges_below_the_cutoff() {
        // Bottom of the loop in ぼ. The surrounding columns bend up.
        let arc = [74, 5, 71, 241, 255, 252, 4, 24, 26];
        let expected = [74, 34, 71, 241, 255, 252, 4, 32, 26];
        let transpose = |a: [u8; 9]| std::array::from_fn::<_, 9, _>(|i| a[i % 3 * 3 + i / 3]);
        for (src, result) in [(arc, expected), (transpose(arc), transpose(expected))] {
            let mut pixels = src;
            even_turns(&src, &mut pixels, 3);
            assert_eq!(pixels, result);
            let mut reversed = src;
            reversed.reverse();
            pixels = reversed;
            even_turns(&reversed, &mut pixels, 3);
            pixels.reverse();
            assert_eq!(pixels, result);
        }

        // An empty inner edge or flanks on opposite sides give no
        // evidence of a turn.
        for src in [
            [74, 0, 71, 241, 255, 252, 4, 24, 26],
            [74, 5, 4, 241, 255, 252, 4, 24, 71],
        ] {
            let mut pixels = src;
            even_turns(&src, &mut pixels, 3);
            assert_eq!(pixels, src);
        }
    }

    #[test]
    fn leave_gaps_and_even_sections_alone_at_a_turn() {
        let base = [66, 255, 47, 10, 255, 76, 35, 255, 72];
        let mut side = base;
        even_turns(&base, &mut side, 3);
        assert_eq!(side, [66, 255, 47, 31, 255, 79, 35, 255, 72]);
        let gap = [0, 66, 255, 47, 128, 10, 255, 76, 0, 35, 255, 72];
        let mut adjacent = gap;
        even_turns(&gap, &mut adjacent, 4);
        assert_eq!(adjacent, gap);
        let flat = [10, 255, 76].repeat(3);
        let mut straight = flat.clone();
        even_turns(&flat, &mut straight, 3);
        assert_eq!(straight, flat);
    }

    #[test]
    fn reinforce_only_the_partial_edges_of_a_slanted_stroke() {
        let mut pixels = [0, 163, 193, 0, 0, 38, 252, 63, 0, 0, 177, 178];
        even_strokes(&mut pixels, 4, false);
        assert_eq!(pixels, [0, 163, 193, 0, 0, 47, 252, 72, 0, 0, 177, 178]);
        let mut turned = [0, 0, 0, 163, 38, 0, 193, 252, 177, 0, 63, 178];
        even_strokes(&mut turned, 3, false);
        assert_eq!(turned, [0, 0, 0, 163, 47, 0, 193, 252, 177, 0, 72, 178]);
        let flat = [36, 255, 36, 36, 255, 36, 36, 255, 36];
        let gap = [163, 193, 0, 0, 38, 252, 63, 160, 0, 177, 178, 0];
        let mut adjacent = gap;
        even_strokes(&mut adjacent, 4, false);
        assert_eq!(adjacent, gap);
        let empty = [163, 193, 0, 0, 252, 63, 0, 177, 178];
        let wrap = [0, 80, 255, 40, 0, 0, 50, 0, 0];
        for input in [flat, empty, wrap] {
            let mut samples = input;
            even_strokes(&mut samples, 3, false);
            assert_eq!(input, samples);
        }
    }

    #[test]
    fn separates_uprights_without_altering_row_weight_or_centroid() {
        // Left outer stroke and inner box in 風 at 16 px.
        let mut pixels = [141, 150, 123, 127, 151, 140, 123, 127, 168, 124, 123, 127];
        let original = pixels;
        separate_verticals(&mut pixels, 4);
        assert_eq!(
            pixels,
            [165, 126, 99, 151, 175, 116, 99, 151, 192, 100, 99, 151]
        );
        for (a, b) in original.chunks_exact(4).zip(pixels.chunks_exact(4)) {
            let moments = |row: &[u8]| {
                row.iter().enumerate().fold((0, 0), |(m, x), (i, &v)| {
                    (m + v as usize, x + i * v as usize)
                })
            };
            assert_eq!(moments(a), moments(b));
        }
        let mut reflected = original;
        reflected.reverse();
        separate_verticals(&mut reflected, 4);
        reflected.reverse();
        assert_eq!(pixels, reflected);
    }

    #[test]
    fn ignores_crossings_isolated_rows_and_strokes_with_an_existing_gap() {
        let gap = [175, 79, 79, 175];
        let diagonal = [141, 150, 123, 127, 168, 124, 123, 127];
        let crossing = [128; 10];
        let solid = [255; 12];
        let stripe = [120; 4];
        for (src, w) in [
            (&gap.repeat(3)[..], 4),
            (&diagonal, 4),
            (&crossing, 5),
            (&solid, 4),
            (&stripe, 4),
            (&crossing, 0),
            (&crossing, 2),
        ] {
            let mut pixels = src.to_vec();
            separate_verticals(&mut pixels, w);
            assert_eq!(pixels, src);
        }
    }
}
