//! Separate dense horizontal stems in small grayscale Han outlines.
//! Work once on a cache miss, before antialiasing. Pixel coordinates are
//! FreeType 26.6 values, positive upwards.
use freetype::ffi::FT_Pos as Pos;
use freetype::{GlyphSlot, Vector};

const PX: Pos = 64;

#[derive(Default, Copy, Clone)]
struct Bar {
    y: Pos,
    left: Pos,
    right: Pos,
}

// A row of three or more thin strokes needs a clear pixel between adjacent
// strokes. Leave unrelated strokes in separate radicals out of the fit.
fn fit(
    points: &mut [Vector],
    ends: &[i16],
    tags: &[std::ffi::c_char],
    em: Pos,
    bounds: (Pos, Pos),
) -> Option<Pos> {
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
            if let Some(growth) = spread(points, run, bounds) {
                return Some(growth);
            }
        }
    }
    None
}

fn spread(points: &mut [Vector], run: &[Bar], bounds: (Pos, Pos)) -> Option<Pos> {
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
    for p in points {
        p.y += offset(p.y)
    }
    Some(offset(max) - offset(min))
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
    growth: Pos,
) {
    let radius = (growth / 2).min(PX);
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

/// # Safety
/// The caller must own the freshly loaded slot with no outstanding borrows
/// of the underlying outline points.
pub(super) unsafe fn align(
    slot: &GlyphSlot,
    em: u32,
    ascent: i32,
    height: i32,
    phase: Option<Pos>,
) {
    // Leave at least one scanline clear before the next row.
    let bounds = ((ascent - height + 1) as Pos * PX, ascent as Pos * PX);
    let o = &slot.raw().outline;
    if slot.outline().is_none() || o.n_contours < 3 || o.n_points < 12 {
        return;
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
            .all(|p| p.x.abs_diff(0) < 4096 && p.y.abs_diff(0) < 4096)
        {
            let Some(growth) = fit(points, ends, tags, em as Pos, bounds) else {
                return;
            };
            let Some(dx) = phase else { return };
            if points
                .iter()
                .all(|p| (dx..=dx + em as Pos * PX).contains(&p.x))
            {
                balance_width(points, ends, tags, em as Pos, dx, growth);
            }
        }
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
