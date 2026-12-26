//! Separate dense horizontal stems in small grayscale Han outlines.
//! Fit the outline on a cache miss and keep small openings in its mask.
//! Outline coordinates are FreeType 26.6 values, positive upwards.
use freetype::ffi::FT_Pos as Pos;
use freetype::{GlyphSlot, Vector};

mod choice;
mod stack;
mod side;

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
    pub(super) raise: bool,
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
            if let Some(fit) = spread(points, ends, run, bounds, em, false) {
                return Some(fit);
            }
        }
    }
    // A lower component such as 言 needs eleven rows for six strokes.
    // Its bottom box may already span exactly two pixels. Try including
    // that stroke only after every centered fit has failed. A long bar
    // across the glyph avoids stretching an adjacent radical.
    let run = bars.get(..6)?;
    if !run
        .windows(2)
        .all(|pair| (PX + 8..=2 * PX).contains(&(pair[1].y - pair[0].y)))
        || run[4].right - run[4].left < em * PX * 3 / 4
        || run.iter().map(|s| s.right).min()? - run.iter().map(|s| s.left).max()? < em * PX / 3
    {
        return None;
    }
    spread(points, ends, run, bounds, em, true)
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

fn spread(
    points: &mut [Vector],
    ends: &[i16],
    run: &[Bar],
    bounds: (Pos, Pos),
    em: Pos,
    lower: bool,
) -> Option<Fit> {
    let low = run[0].y;
    let last = run.len() - 1;
    let high = run[last].y;
    if high - low >= last as Pos * PX * 7 / 4 {
        return None;
    }
    let min = points.iter().map(|p| p.y).min().unwrap();
    let max = points.iter().map(|p| p.y).max().unwrap();
    let (target, limit) = if lower {
        // Put the base one row below its original center. Leave at
        // least four rows for the upper component after fitting.
        let target = low.div_euclid(PX) * PX - PX / 2;
        let top = target + 2 * PX * last as Pos;
        if low - min > PX || max - high < 5 * PX || max + PX - (top + PX / 2) < 4 * PX {
            return None;
        }
        (target, 2 * PX + PX / 4)
    } else {
        // Keep the center within half a pixel and allow a quarter
        // pixel of remaining antialiasing at either extreme.
        (
            ((low + high) / 2).div_euclid(PX) * PX + PX / 2 - last as Pos * PX,
            5 * PX / 4,
        )
    };
    let mut shifts = [0; 16];
    for (i, bar) in run.iter().enumerate() {
        let d = target + 2 * PX * i as Pos - bar.y;
        if d.abs() > limit {
            return None;
        }
        shifts[i] = if lower { d } else { d.clamp(-PX, PX) };
    }
    // Move the rest of the character by whole pixels to preserve its
    // existing hinting. Ease into that translation over the next pixel.
    let outside = |shift: Pos, dist: Pos| {
        let rounded = (shift + PX / 2).div_euclid(PX) * PX;
        shift + (rounded - shift) * dist.min(PX) / PX
    };
    let offset = |y: Pos| {
        if y < low - PX / 2 {
            if lower {
                // Keep the feet of the box on the same row as its base.
                return target - PX / 2 - y;
            }
            return outside(shifts[0], low - PX / 2 - y);
        }
        if y > high + PX / 2 {
            if lower {
                // Leave the small openings just above the run intact.
                // Ease back to one pixel over at least two outer rows.
                let start = high + 3 * PX;
                return shifts[last] + (PX - shifts[last]) * (y - start).max(0) / (max - start);
            }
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
    if min + offset(min) < bounds.0 || max + offset(max) > bounds.1 {
        return None;
    }
    let growth = offset(max) - offset(min);
    let band = if !lower && growth == 2 * PX {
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
    // Keep the original bottom when the fit adds a single row below.
    // The top edge is exclusive. A balanced two-row expansion stays put.
    let (bottom, top) = (fitted(min), fitted(max));
    let raise = top + PX <= bounds.1
        && (top - 1).div_euclid(PX) == (max - 1).div_euclid(PX)
        && bottom.div_euclid(PX) == min.div_euclid(PX) - 1;
    // At 12 and 13 px a two-row extension changes proportions too much.
    // Keep the original lower edge and allow one additional row above.
    if em < 14 {
        let lift = if raise { PX } else { 0 };
        if bottom + lift != min || top + lift > max + PX {
            return None;
        }
    }
    for p in points {
        p.y = fitted(p.y);
    }
    // A quarter pixel per side on compacted glyphs keeps the verticals
    // of small boxes close to their hinted columns.
    Some(Fit {
        raise,
        extra_width: if lower || band.is_some() {
            PX / 2
        } else {
            growth
        },
        compact_row: if lower {
            Some(((high + shifts[last]).div_euclid(PX) + 3) as i32)
        } else {
            band.map(|(dir, start)| {
                // The two outer rows now meet in a single pixel. Round down
                // from its center so negative coordinates select the same row.
                (dir * (start + PX + PX / 2)).div_euclid(PX) as i32
            })
        },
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

/// Return mask and placement adjustments for the fitted outline.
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
    bold: bool,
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
        let mut trial = None;
        let fit = if bold {
            stack::fit(points, ends, tags, em as Pos, bounds, true, &mut trial)?
        } else {
            let fit = fit(points, ends, tags, em as Pos, bounds).or_else(|| {
                // Keep the tighter height limits of the compact 12–13 px path.
                if em < 14 {
                    return None;
                }
                stack::fit(points, ends, tags, em as Pos, bounds, false, &mut trial)
            });
            // With no vertical fit, preserve the regular curve path in
            // the caller. Horizontal spacing alone needs no mask adjustment.
            if fit.is_none() && (14..=18).contains(&em) {
                if let Some(dx) = phase {
                    side::separate(points, ends, tags, em as Pos, dx);
                }
            }
            fit?
        };
        if let Some(dx) = phase {
            if points
                .iter()
                .all(|p| (dx..=dx + em as Pos * PX).contains(&p.x))
            {
                balance_width(points, ends, tags, em as Pos, dx, fit.extra_width);
            }
        }
        if let Some(trial) = trial {
            // Judge the final columns after any width adjustment.
            if !trial.select(slot, points, ends, tags) {
                return None;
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
    fn lower_six_strokes_need_a_wide_bar_and_room_above() {
        // The centered fit would move the first stem by over two pixels.
        let mut outline = bars(&[-84, 19, 109, 183, 263, 338, 743]);
        let ends = [3, 7, 11, 15, 19, 23, 27];
        let tags = [1; 28];
        let bounds = (-256, 832);
        let mut side = outline.clone();
        assert!(fit(&mut side, &ends, &tags, 14, bounds).is_none());
        assert_eq!(side, outline);

        outline[17].x = 840;
        outline[18].x = 840;
        for cell in [(-128, 832), (-256, 768)] {
            let mut tight = outline.clone();
            assert!(fit(&mut tight, &ends, &tags, 14, cell).is_none());
            assert_eq!(tight, outline);
        }
        let before = outline.clone();
        let result = fit(&mut outline, &ends, &tags, 14, bounds).unwrap();
        assert!(!result.raise);
        assert_eq!(result.compact_row, Some(10));
        for (i, bar) in outline[..24].chunks_exact(4).enumerate() {
            assert_eq!(bar[0].y, -160 + 2 * PX * i as Pos - 20);
            assert_eq!(bar[2].y - bar[0].y, 40);
        }
        assert_eq!(outline[26].y, before[26].y + PX);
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
                    raise: false,
                    compact_row: None
                })
            );
            assert_eq!(
                fit(&mut p, &ends[..5], &[1; 21], 16, bounds),
                Some(Fit {
                    extra_width: PX / 2,
                    raise: dir == 1,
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
    fn extra_row_goes_above_when_the_cell_has_room() {
        for base in [0, -2 * PX] {
            let mut roomy = bars(&[base + 95, base + 191, base + 287]);
            let mut tight = roomy.clone();
            let place = |points: &mut [Vector], ceiling| {
                fit(points, &[3, 7, 11], &[1; 12], 16, (base, base + ceiling))
                    .unwrap()
                    .raise
            };
            assert!(place(&mut roomy, 6 * PX));
            assert!(!place(&mut tight, 5 * PX));
            assert_eq!(roomy, tight);
        }
        // Already grew upwards. Moving again would lift the bottom.
        let mut above = bars(&[96, 192, 288]);
        let fit = fit(&mut above, &[3, 7, 11], &[1; 12], 16, (0, 960)).unwrap();
        assert!(!fit.raise);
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
