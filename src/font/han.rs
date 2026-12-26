//! Separate dense horizontal stems in small grayscale Han outlines.
//! Fit the outline on a cache miss and keep small openings in its mask.
//! Outline coordinates are FreeType 26.6 values, positive upwards.
use freetype::ffi::FT_Pos as Pos;
use freetype::{GlyphSlot, Vector};

const PX: Pos = 64;

#[derive(Default, Copy, Clone)]
struct Bar {
    y: Pos,
    left: Pos,
    right: Pos,
}

#[derive(Debug, PartialEq)]
pub(super) struct Fit {
    extra_width: Pos,
    // Baseline-relative pixel row in the positive-up outline coordinates.
    pub(super) compact_row: Option<i32>,
    pub(super) lower: bool,
}

// A row of three or more thin strokes needs a clear pixel between adjacent
// strokes. Leave unrelated strokes in separate radicals out of the fit.
fn fit(
    points: &mut [Vector],
    ends: &[i16],
    tags: &[std::ffi::c_char],
    em: Pos,
    bounds: (Pos, Pos),
) -> Option<Fit> {
    let min = em * PX / 4;
    // Bound both stack space and pair comparisons for complex outlines.
    let mut edges = [(0, 0, 0); 48];
    let mut n = 0;
    let mut start = 0;
    let mut area = 0i64;
    for &end in ends {
        let next = end as usize + 1;
        let mut prev = end as usize;
        for i in start..next {
            let (a, b) = (&points[prev], &points[i]);
            // TrueType and CFF use opposite winding conventions.
            area += (a.x - b.x) as i64 * (a.y + b.y) as i64;
            if a.y == b.y && (a.x - b.x).abs() >= min && tags[prev] & tags[i] & 1 != 0 {
                if n == edges.len() {
                    return None;
                }
                edges[n] = (a.y, a.x, b.x);
                n += 1;
            }
            prev = i;
        }
        start = next;
    }
    if n < 6 || area == 0 {
        return None;
    }
    let mut bars = [Bar::default(); 16];
    let mut count = 0;
    for &(y, x1, x2) in &edges[..n] {
        if (x1 < x2) != (area > 0) {
            continue;
        }
        for &(top, u, v) in &edges[..n] {
            if !(PX / 2..=PX).contains(&(top - y)) || (u < v) == (x1 < x2) {
                continue;
            }
            let left = x1.min(x2).max(u.min(v));
            let right = x1.max(x2).min(u.max(v));
            if right - left < min {
                continue;
            }
            if count == bars.len() {
                return None;
            }
            bars[count] = Bar {
                y: (y + top) / 2,
                left,
                right,
            };
            count += 1;
        }
    }
    let bars = &mut bars[..count];
    bars.sort_unstable_by_key(|s| s.y);
    for run in bars.chunk_by(|a, b| (PX + 8..2 * PX).contains(&(b.y - a.y))) {
        if run.len() < 3 {
            continue;
        }
        let left = run.iter().map(|s| s.left).max().unwrap();
        let right = run.iter().map(|s| s.right).min().unwrap();
        if right - left >= 2 * PX {
            if let Some(fit) = spread(points, ends, run, bounds) {
                return Some(fit);
            }
        }
    }
    None
}

// Look for two rows that can share one pixel on the longer side of
// the run. Leave two rows clear at both ends of the search. Work in
// coordinates increasing away from the run, mirroring the lower side.
fn compact_band(
    points: &[Vector],
    ends: &[i16],
    run: (Pos, Pos),
    extent: (Pos, Pos),
) -> Option<(Pos, Pos)> {
    let (low, high) = run;
    let (min, max) = extent;
    let (dir, inner, outer) = if max - high >= low - min {
        (1, high, max)
    } else {
        (-1, -low, -min)
    };
    let first = inner.div_euclid(PX) + 4;
    let last = outer.div_euclid(PX) - 3;
    'rows: for row in first..=last {
        // Even a short horizontal edge near this boundary can border a
        // one-pixel opening. Include the closing edge of each contour.
        let center = row * PX;
        let mut start = 0;
        for &end in ends {
            let mut prev = points[end as usize];
            for &p in &points[start..=end as usize] {
                if p.y == prev.y && (dir * p.y - center).abs() <= PX / 4 {
                    continue 'rows;
                }
                prev = p;
            }
            start = end as usize + 1;
        }
        return Some((dir, center - PX));
    }
    None
}

// Approximate curves by their control polygons. Signed area subtracts
// counters regardless of winding convention. The slot limits in align
// keep the cross products and first moments within i64.
fn center_y(points: &[Vector], ends: &[i16]) -> Option<f64> {
    let (mut area, mut moment) = (0i64, 0i64);
    let mut start = 0;
    for &end in ends {
        let mut a = points[end as usize];
        for &b in &points[start..=end as usize] {
            let cross = a.x as i64 * b.y as i64 - b.x as i64 * a.y as i64;
            area += cross;
            moment += cross * (a.y + b.y) as i64;
            a = b;
        }
        start = end as usize + 1;
    }
    (area != 0).then(|| moment as f64 / (3. * area as f64))
}

fn spread(points: &mut [Vector], ends: &[i16], run: &[Bar], bounds: (Pos, Pos)) -> Option<Fit> {
    let low = run[0].y;
    let last = run.len() - 1;
    let high = run[last].y;
    // Keep the center of the group within half a pixel and the thickness
    // of each stem intact. Decline fits needing more than one pixel of
    // motion plus a quarter pixel of remaining antialiasing.
    if high - low >= last as Pos * PX * 7 / 4 {
        return None;
    }
    let target = ((low + high) / 2).div_euclid(PX) * PX + PX / 2 - last as Pos * PX;
    let mut shifts = [0; 16];
    for (i, bar) in run.iter().enumerate() {
        let d = target + 2 * PX * i as Pos - bar.y;
        if d.abs() > PX * 5 / 4 {
            return None;
        }
        shifts[i] = d.clamp(-PX, PX);
    }
    // Move the rest of the character by whole pixels to preserve its
    // existing hinting. Ease into that translation over the next pixel.
    let outside = |shift: Pos, dist: Pos| {
        let rounded = (shift + PX / 2).div_euclid(PX) * PX;
        shift + (rounded - shift) * dist.min(PX) / PX
    };
    let offset = |y: Pos| {
        if y < low - PX / 2 {
            return outside(shifts[0], low - PX / 2 - y);
        }
        if y > high + PX / 2 {
            return outside(shifts[last], y - high - PX / 2);
        }
        for i in 0..last {
            let a = run[i].y + PX / 2;
            let b = run[i + 1].y - PX / 2;
            if y <= a {
                return shifts[i];
            }
            if y < b {
                return shifts[i] + (shifts[i + 1] - shifts[i]) * (y - a) / (b - a);
            }
        }
        shifts[last]
    };
    let min = points.iter().map(|p| p.y).min().unwrap();
    let max = points.iter().map(|p| p.y).max().unwrap();
    if min + offset(min) < bounds.0 || max + offset(max) > bounds.1 {
        return None;
    }
    let growth = offset(max) - offset(min);
    let band = if growth == 2 * PX {
        compact_band(points, ends, (low, high), (min, max))
    } else {
        None
    };
    let fitted = |y: Pos| {
        let mut shift = offset(y);
        if let Some((dir, start)) = band {
            // Ease the whole-pixel shift back to zero over just these
            // two rows. The fitted stems and the far edge stay hinted.
            shift -= dir * (dir * y - start).clamp(0, 2 * PX) / 2;
        }
        y + shift
    };
    // Only an extra row at the top presents a choice of placement.
    // Keep the existing bottom clearance even after a one-pixel move.
    let (bottom, top) = (fitted(min), fitted(max));
    let can_lower = bottom - PX >= bounds.0
        && bottom.div_euclid(PX) == min.div_euclid(PX)
        && (top - 1).div_euclid(PX) == (max - 1).div_euclid(PX) + 1;
    let before = if can_lower {
        center_y(points, ends)
    } else {
        None
    };
    for p in &mut *points {
        p.y = fitted(p.y);
    }
    // Preserve the font's own center. Require half a pixel of drift
    // plus a sixteenth for uncertainty in the polygon approximation.
    // Measure before widening so all horizontal phases agree.
    let lower = before.is_some_and(|old| {
        center_y(points, ends).is_some_and(|new| new - old >= (PX / 2 + PX / 16) as f64)
    });
    // With only one row of residual growth a quarter pixel per side
    // keeps the verticals of small boxes close to their hinted columns.
    Some(Fit {
        lower,
        extra_width: if band.is_some() { PX / 2 } else { growth },
        compact_row: band.map(|(dir, start)| {
            // The two outer rows now meet in a single pixel. Round down
            // from its center so negative coordinates select the same row.
            (dir * (start + PX + PX / 2)).div_euclid(PX) as i32
        }),
    })
}

// Keep the em bounds symmetric and the advance fixed. Spend at most one pixel on each
// side, only when vertical fitting made this character taller. Give columns
// with long vertical stems less of the extra width than open columns.
fn balance_width(
    points: &mut [Vector],
    ends: &[i16],
    tags: &[std::ffi::c_char],
    em: Pos,
    phase: Pos,
    extra_width: Pos,
) {
    let radius = (extra_width / 2).min(PX);
    if radius <= 0 || !(14..=18).contains(&em) {
        return;
    }
    let mut weights = [4; 18];
    let mut start = 0;
    for &end in ends {
        let mut j = end as usize;
        for i in start..=end as usize {
            let (a, b) = (points[j], points[i]);
            if a.x == b.x && (a.y - b.y).abs() >= PX * 3 / 2 && tags[i] & tags[j] & 1 != 0 {
                // Protect the column containing the edge.
                let x = a.x - phase;
                let col = x.div_euclid(PX);
                if (0..em).contains(&col) {
                    weights[col as usize] = 1
                }
            }
            j = i;
        }
        start = end as usize + 1;
    }
    // Integrate the weights to obtain a continuous, monotone mapping.
    let mut prefix = [0; 19];
    for i in 0..em as usize {
        prefix[i + 1] = prefix[i] + weights[i];
    }
    let total = prefix[em as usize] * PX;
    for p in points {
        let x = (p.x - phase).clamp(0, em * PX);
        let i = (x / PX).min(em - 1) as usize;
        let distance = prefix[i] * PX + (x - i as Pos * PX) * weights[i];
        p.x += radius * (2 * distance - total) / total;
    }
}

// A two-row fit can leave faint coverage in small openings. Inspect
// the fitted row and its two neighbors on either side. Read unmodified
// samples so the result is independent of traversal order.
pub(super) fn open_gaps(pixels: &mut [u8], width: usize, row: i32) {
    if width < 3 {
        return;
    }
    let height = pixels.len() / width;
    let row = row as usize;
    if row >= height || height < 3 {
        return;
    }
    let first = row.saturating_sub(3);
    let end = (row + 4).min(height);
    let band = &mut pixels[first * width..end * width];
    let src = band.to_vec();
    for y in 1..(end - first - 1) {
        for x in 1..width - 1 {
            let i = y * width + x;
            let (left, right) = (src[i - 1], src[i + 1]);
            let (up, down) = (src[i - width], src[i + width]);
            // A dip along one axis can be the crest of a stroke across
            // the other. Preserve it, and keep at least half the coverage.
            if src[i] >= left.max(right) || src[i] >= up.max(down) {
                continue;
            }
            let rim = left.min(right).max(up.min(down));
            let dip = rim.saturating_sub(src[i]);
            band[i] -= (dip - dip / 4).min(src[i] / 2);
        }
    }
}

/// Return the mask and placement adjustments for a fitted outline.
///
/// # Safety
/// The caller must own the freshly loaded slot with no outstanding borrows
/// of the underlying outline points.
pub(super) unsafe fn align(
    slot: &GlyphSlot,
    em: u32,
    ascent: i32,
    height: i32,
    phase: Option<Pos>,
) -> Option<Fit> {
    // Leave at least one scanline clear before the next row.
    let bounds = ((ascent - height + 1) as Pos * PX, ascent as Pos * PX);
    let o = &slot.raw().outline;
    if slot.outline().is_none() || o.n_contours < 3 || o.n_points < 12 {
        return None;
    }
    // SAFETY: a successful outline load supplies disjoint arrays of these
    // lengths until the next load/render. The private caller retains no
    // point references. Only the current slot's point coordinates change.
    unsafe {
        let points = std::slice::from_raw_parts_mut(o.points, o.n_points as usize);
        let ends = std::slice::from_raw_parts(o.contours, o.n_contours as usize);
        let tags = std::slice::from_raw_parts(o.tags, o.n_points as usize);
        if points
            .iter()
            .any(|p| p.x.abs_diff(0) >= 4096 || p.y.abs_diff(0) >= 4096)
        {
            return None;
        }
        let fit = fit(points, ends, tags, em as Pos, bounds)?;
        if let Some(dx) = phase {
            if points
                .iter()
                .all(|p| (dx..=dx + em as Pos * PX).contains(&p.x))
            {
                balance_width(points, ends, tags, em as Pos, dx, fit.extra_width);
            }
        }
        Some(fit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bars(centers: &[Pos]) -> Vec<Vector> {
        centers
            .iter()
            .flat_map(|&y| {
                [
                    Vector { x: 0, y: y - 20 },
                    Vector { x: 512, y: y - 20 },
                    Vector { x: 512, y: y + 20 },
                    Vector { x: 0, y: y + 20 },
                ]
            })
            .collect()
    }

    #[test]
    fn crowded_stems_keep_weight_and_gain_clear_scanlines() {
        for reverse in [false, true] {
            let mut p = bars(&[150, 234, 320, 405]);
            if reverse {
                for contour in p.chunks_exact_mut(4) {
                    contour.reverse()
                }
            }
            let before = p.clone();
            assert!(fit(&mut p, &[3, 7, 11, 15], &[1; 16], 16, (-256, 960)).is_some());
            for (old, new) in before.iter().zip(&p) {
                assert_eq!(old.x, new.x);
                assert!(old.y.abs_diff(new.y) <= 64);
            }
            let mut last = None;
            for bar in p.chunks_exact(4) {
                let bottom = bar.iter().map(|p| p.y).min().unwrap();
                let top = bar.iter().map(|p| p.y).max().unwrap();
                assert_eq!(top - bottom, 40);
                assert_eq!(top / PX, bottom / PX);
                if let Some(prev) = last {
                    assert_eq!(bottom / PX, prev + 2);
                }
                last = Some(top / PX);
            }
        }
    }

    #[test]
    fn recover_one_row_on_either_side_without_moving_the_fitted_stems() {
        for dir in [1, -1] {
            let mut p = bars(&[150, 234, 320, 405]);
            // Only the boundary at row ten has enough clearance.
            for (i, y) in [-PX, 9 * PX, 10 * PX, 11 * PX, 13 * PX + 32]
                .into_iter()
                .enumerate()
            {
                p.push(Vector { x: i as Pos * 8, y });
            }
            for point in &mut p {
                point.y *= dir;
            }
            let mut guarded = p.clone();
            // A short closing edge bordering a counter prevents the fit.
            for (x, y) in [(40, 10 * PX), (60, 11 * PX), (80, 10 * PX)] {
                guarded.push(Vector { x, y: y * dir });
            }
            let bounds = (-16 * PX, 16 * PX);
            let ends = [3, 7, 11, 15, 20, 23];
            assert_eq!(
                fit(&mut guarded, &ends, &[1; 24], 16, bounds),
                Some(Fit {
                    extra_width: 2 * PX,
                    lower: false,
                    compact_row: None
                })
            );
            assert_eq!(
                fit(&mut p, &ends[..5], &[1; 21], 16, bounds),
                Some(Fit {
                    extra_width: PX / 2,
                    lower: false,
                    compact_row: Some(if dir > 0 { 10 } else { -11 })
                })
            );
            assert_eq!(p[..16], guarded[..16]);
            let rows: Vec<_> = p[16..].iter().map(|point| point.y * dir).collect();
            assert_eq!(
                rows,
                [-2 * PX, 10 * PX, 10 * PX + 32, 11 * PX, 13 * PX + 32]
            );
        }
    }

    #[test]
    fn lower_only_when_the_extra_top_row_pulls_the_center_up() {
        for dx in [0, 21, 43] {
            for reverse in [false, true] {
                let mut outline = bars(&[96, 192, 288, 480, 640]);
                for p in &mut outline {
                    p.x += dx;
                }
                if reverse {
                    for contour in outline.chunks_exact_mut(4) {
                        contour.reverse();
                    }
                }
                let ends = [3, 7, 11, 15, 19];
                let mut short = outline[..12].to_vec();
                let mut tight = outline.clone();
                // The lower three stems alone shift the center by exactly
                // half a pixel. Keep the original position in a close call.
                assert!(
                    !fit(&mut short, &ends[..3], &[1; 12], 16, (0, 960))
                        .unwrap()
                        .lower
                );
                assert!(
                    fit(&mut outline, &ends, &[1; 20], 16, (0, 960))
                        .unwrap()
                        .lower
                );
                assert!(
                    !fit(&mut tight, &ends, &[1; 20], 16, (64, 960))
                        .unwrap()
                        .lower
                );
                assert_eq!(outline, tight);
            }
        }
    }

    #[test]
    fn centroid_subtracts_counters_and_ignores_zero_area() {
        let mut outline = bars(&[128, 140]);
        for p in &mut outline[4..] {
            p.x = 128 + p.x / 2;
            p.y = 140 + (p.y - 140) / 4;
        }
        outline[4..].reverse();
        assert_eq!(center_y(&outline, &[3, 7]), Some((8. * 128. - 140.) / 7.));
        assert_eq!(center_y(&outline[..2], &[1]), None);
    }

    #[test]
    fn open_faint_gaps_but_preserve_strokes_and_smooth_edges() {
        let center = |left, right, up, down, ink| {
            let mut mask = [0, up, 0, left, ink, right, 0, down, 0];
            open_gaps(&mut mask, 3, 1);
            mask[4]
        };
        assert_eq!(center(200, 220, 160, 0, 80), 40);
        assert_eq!(center(0, 160, 220, 200, 80), 40);
        assert_eq!(center(200, 220, 160, 0, 0), 0);
        assert_eq!(center(255, 255, 0, 0, 170), 170);
        assert_eq!(center(0, 0, 255, 255, 170), 170);
        assert_eq!(center(50, 150, 50, 150, 100), 100);
    }

    #[test]
    fn only_touch_the_compacted_row_and_two_rows_on_each_side() {
        let mut mask = [200; 3 * 9];
        for y in [1, 3, 6] {
            mask[3 * y + 1] = 64;
        }
        let mut expected = mask;
        for row in [-1, 9] {
            open_gaps(&mut mask, 3, row);
            assert_eq!(mask, expected);
        }
        open_gaps(&mut mask, 3, 4);
        expected[3 * 3 + 1] = 32;
        expected[3 * 6 + 1] = 32;
        assert_eq!(mask, expected);
    }

    #[test]
    fn width_follows_height_without_disturbing_subpixel_offsets() {
        for phase in [0, 21, 43] {
            let mut points: Vec<_> = (0..=16 * PX)
                .map(|x| Vector { x: x + phase, y: 0 })
                .collect();
            let original = points.clone();
            balance_width(&mut points, &[1024], &[1; 1025], 16, phase, 0);
            assert_eq!(points, original);
            balance_width(&mut points, &[1024], &[1; 1025], 16, phase, 2 * PX);
            assert_eq!(points[0].x, phase - PX);
            assert_eq!(points[1024].x, phase + 17 * PX);
            assert!(points.windows(2).all(|pair| pair[0].x < pair[1].x));
            for (a, b) in original.iter().zip(points) {
                assert!(a.x.abs_diff(b.x) <= PX as u64);
                assert_eq!(a.y, b.y);
            }
        }
    }

    #[test]
    fn distribute_extra_width_away_from_vertical_edges() {
        let mut p = [
            Vector { x: 2 * PX, y: 0 },
            Vector {
                x: 2 * PX,
                y: 3 * PX,
            },
            Vector {
                x: 3 * PX,
                y: 3 * PX,
            },
            Vector {
                x: 4 * PX,
                y: 3 * PX,
            },
            Vector {
                x: 5 * PX,
                y: 3 * PX,
            },
        ];
        balance_width(&mut p, &[4], &[1; 5], 16, 0, 2 * PX);
        assert_eq!(p[0].x, p[1].x);
        assert!(p[2].x - p[1].x < p[4].x - p[3].x);
    }

    #[test]
    fn preserve_spaced_stems_separate_radicals_curves_and_tight_cells() {
        for case in 0..4 {
            let mut p = if case == 0 {
                bars(&[96, 224, 352])
            } else {
                bars(&[150, 234, 320])
            };
            let mut tags = [1; 12];
            if case == 1 {
                for point in &mut p[..4] {
                    point.x += 600
                }
            }
            if case == 2 {
                tags[0] = 0
            }
            let before = p.clone();
            let bottom = if case == 3 { 120 } else { 0 };
            assert!(fit(&mut p, &[3, 7, 11], &tags, 16, (bottom, 960)).is_none());
            assert_eq!(p, before);
        }
    }
}
