//! Align long stacks of horizontal strokes including split and hairline strokes.
use super::{Fit, Pos, Vector, PX};

pub(super) fn fit(
    points: &mut [Vector],
    ends: &[i16],
    tags: &[std::ffi::c_char],
    em: Pos,
    bounds: (Pos, Pos),
    bold: bool,
    trial: &mut Option<super::choice::Trial>,
) -> Option<Fit> {
    // A vertical stroke often splits a horizontal edge into two short
    // segments. Combine their lengths only at the same height and winding.
    // In lighter faces a bar divided by a wide stem may end just
    // outside the central fifth of the em. Use the middle third here.
    let (left, right) = if bold {
        (em * PX * 2 / 5, em * PX * 3 / 5)
    } else {
        (em * PX / 3, em * PX * 2 / 3)
    };
    // Track each edge's height, signed length and horizontal extent.
    let mut edges = [(0, 0, 0, 0); 48];
    let mut n = 0;
    let mut start = 0;
    let mut area = 0i64;
    for &end in ends {
        let mut prev = end as usize;
        for i in start..=end as usize {
            let (a, b) = (points[prev], points[i]);
            let dx = b.x - a.x;
            area -= dx as i64 * (a.y + b.y) as i64;
            if a.y == b.y && dx.abs() >= em * PX / 7 && tags[prev] & tags[i] & 1 != 0
                && a.x.min(b.x) < right && a.x.max(b.x) > left
            {
                if let Some(edge) = edges[..n].iter_mut().find(|e| e.0 == a.y && (e.1 > 0) == (dx > 0)) {
                    edge.1 += dx;
                    edge.2 = edge.2.min(a.x.min(b.x));
                    edge.3 = edge.3.max(a.x.max(b.x));
                } else {
                    *edges.get_mut(n)? = (a.y, dx, a.x.min(b.x), a.x.max(b.x));
                    n += 1;
                }
            }
            prev = i;
        }
        start = end as usize + 1;
    }
    // Compact cells rarely have room for five bars. Preview even
    // four when the horizontal extents share a column.
    let compact = em < 14;
    let required = if compact { 4 } else { 5 };
    if n < 2 * required || area == 0 { return None; }
    // A bar spans only the intersection of its top and bottom edges.
    let mut bars = [(0, 0, 0, 0); 16];
    let mut count = 0;
    let min_edge = em * PX * 3 / 10;
    edges[..n].sort_unstable();
    for (i, &(bottom, dx, x0, x1)) in edges[..n].iter().enumerate() {
        if (dx > 0) != (area > 0) || dx.abs() < min_edge { continue; }
        if count > 0 && bars[count - 1].1 >= bottom { continue; }
        let Some(&(top, _, u, v)) = edges[i + 1..n].iter().find(|&&(y, width, _, _)| {
            (PX / 3..=108).contains(&(y - bottom)) && (width > 0) != (dx > 0) && width.abs() >= min_edge
        }) else { continue; };
        *bars.get_mut(count)? = (bottom, top, x0.max(u), x1.min(v));
        count += 1;
    }
    let center = |&(bottom, top, _, _): &(Pos, Pos, Pos, Pos)| (bottom + top) / 2;
    for run in bars[..count].chunk_by(|a, b| (3 * PX / 4..=9 * PX / 4).contains(&(center(b) - center(a)))) {
        if run.len() < required { continue; }
        // Mincho faces can have sub-half-pixel horizontals even in bold.
        // An isolated narrow pair in a thick stack can instead be a join.
        let fine = run.iter().any(|&(lo, hi, _, _)| hi - lo < PX / 2);
        let widest = run.iter().map(|&(lo, hi, _, _)| hi - lo).max()?;
        if (fine && widest > 36) || (!bold && widest > 72) { continue; }
        let light = !bold || fine;
        let last = run.len() - 1;
        let (low, high) = (center(&run[0]), center(&run[last]));
        let radius = last as Pos * PX;
        if high - low > 2 * radius - PX / 4 { continue; }
        // Bias a near tie upwards to keep the lower edge close to the baseline.
        let mut target = ((low + high) / 2 + PX / 4).div_euclid(PX) * PX + PX / 2 - radius;
        let min = points.iter().map(|p| p.y).min()?;
        let max = points.iter().map(|p| p.y).max()?;
        // A faint overshoot can add a row to the outline box without
        // adding one to the visible glyph. For light stacks reserve the
        // existing bottom row and allow one extra visible row above.
        // Limit the outer translation before moving the inner strokes.
        let overshoot = 3 * PX / 8;
        let baseline = (min + overshoot).div_euclid(PX);
        let bounds = if light {
            let last_row = (max - 1 - overshoot).div_euclid(PX);
            (bounds.0.max(min.min(baseline * PX)), bounds.1.min((last_row + 2) * PX))
        } else {
            bounds
        };
        let box_base = run[0].0 - min <= if light { 5 * PX / 4 } else { PX / 2 };
        if light && box_base && target.div_euclid(PX) < baseline && max - high >= 5 * PX {
            target += PX;
        }
        let top = target + 2 * radius;
        let extended = (target - low).abs().max((top - high).abs()) > 5 * PX / 2;
        // A tightly packed lower box and four more bars need eleven rows.
        // A larger shift is possible only with room above the entire stack.
        if extended && (!light || !box_base || run.len() != 6 || top - high > 4 * PX
            || max - high < 5 * PX)
        {
            continue;
        }
        // Preserve thin horizontal strokes, with a little extra weight
        // for native bold. The atlas handles the gaps separately.
        let half = |i: usize| {
            let r = (run[i].1 - run[i].0) / 2;
            if bold {
                if fine { 23 } else { r.clamp(30, 36) }
            } else {
                r.clamp(if compact { 14 } else { 18 }, 31)
            }
        };
        let start = top + half(last);
        let end = (max + PX).min(bounds.1);
        // Reserve five full rows above the lower stack.
        if extended && end - start < 5 * PX { continue; }
        let outside = |shift: Pos, room: Pos, dist: Pos| {
            let outer = shift.clamp(-PX, PX.min(room.max(0)));
            let span = (2 * PX).max((shift - outer).abs() + PX / 2);
            shift + (outer - shift) * dist.min(span) / span
        };
        let remap = |y: Pos| {
            if y <= run[0].0 {
                let base = target - half(0);
                if box_base {
                    // Leave enough of the feet to reach the original baseline.
                    let foot = if light { (run[0].0 - y).min((base - min).max(0)) } else { 0 };
                    return base - foot;
                }
                return y - outside(run[0].0 - base, min - bounds.0, run[0].0 - y);
            }
            for (i, &(lo, hi, _, _)) in run.iter().enumerate() {
                let middle = target + 2 * PX * i as Pos;
                if y <= hi {
                    return middle - half(i) + (y - lo) * 2 * half(i) / (hi - lo);
                }
                if i < last && y < run[i + 1].0 {
                    let gap = 2 * PX - half(i) - half(i + 1);
                    return middle + half(i) + (y - hi) * gap / (run[i + 1].0 - hi);
                }
            }
            if extended {
                // Distribute the compression across the upper component.
                // Easing over just two rows would close its first opening.
                return start + (y - run[last].1) * (end - start) / (max - run[last].1);
            }
            y + outside(start - run[last].1, bounds.1 - max, y - run[last].1)
        };
        let (bottom, top) = (remap(min), remap(max));
        let delta = (bounds.1 - top).min(0) + (bounds.0 - bottom).max(0);
        if delta.abs() > PX / 8 || bottom + delta < bounds.0 || top + delta > bounds.1
            || top - bottom > (em + 2) * PX + PX / 8
            || (top - bottom) - (max - min) > 3 * PX
        {
            continue;
        }
        // Avoid a lone extra row below when the cell has room above.
        let drop = min.div_euclid(PX) - (bottom + delta).div_euclid(PX);
        let rise = (top + delta - 1).div_euclid(PX) - (max - 1).div_euclid(PX);
        let raise = drop > rise && drop > 0 && top + delta + PX <= bounds.1;
        if drop > 1 || (drop == 1 && rise > 1) { continue; }
        // A stack without a common column can combine independent
        // radicals. Check the mask rather than rejecting every split bar.
        let disjoint = run.iter().map(|s| s.3).min()? - run.iter().map(|s| s.2).max()? < PX;
        // Preserve the original bottom and reserve at most one extra
        // row above, as in the compact three-bar fit.
        if compact && (disjoint || bottom + delta != min || top + delta > max + PX || raise) {
            continue;
        }
        if light && (compact || disjoint || extended || (!box_base && bottom + delta < min)) {
            *trial = Some(super::choice::Trial {
                original: points.to_vec(),
                compact,
                extended: extended.then_some((start + delta, 2 * half(last))),
                disjoint,
                first: (!box_base).then(|| remap(run[0].0) + delta),
            });
        }
        for p in points { p.y = remap(p.y) + delta; }
        let extra_width = ((top - bottom) - (max - min)).clamp(0, PX);
        return Some(Fit { extra_width, compact_row: None, raise });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    // Each half of a divided stroke falls below the width threshold alone.
    fn divided_bars(step: Pos) -> Vec<Vector> {
        let mut points = Vec::new();
        for row in 0..6 {
            let y = row * step;
            for x in [3 * PX, 9 * PX] {
                points.extend([
                    Vector { x, y },
                    Vector { x: x + 4 * PX, y },
                    Vector { x: x + 4 * PX, y: y + PX },
                    Vector { x, y: y + PX },
                ]);
            }
        }
        points
    }

    #[test]
    fn four_compact_bars_require_a_preview_and_a_fixed_base() {
        let mut points = Vec::new();
        for i in 0..4 {
            let y = 4 + 112 * i;
            points.extend([
                Vector { x: 2 * PX, y },
                Vector { x: 10 * PX, y },
                Vector { x: 10 * PX, y: y + 56 },
                Vector { x: 2 * PX, y: y + 56 },
            ]);
        }
        let mut trial = None;
        let ends = [3, 7, 11, 15];
        let bounds = (-3 * PX, 12 * PX);
        assert!(fit(&mut points, &ends, &[1; 16], 14, bounds, false, &mut trial).is_none());
        assert!(trial.is_none());
        assert!(fit(&mut points, &ends, &[1; 16], 12, bounds, false, &mut trial).is_some());
        assert!(trial.is_some_and(|t| t.compact));
        assert_eq!(points[0].y, 4);
        assert_eq!(points[12].y, 4 + 6 * PX);
    }

    #[test]
    fn split_strokes_align_together_in_either_winding() {
        let ends: Vec<i16> = (1..=12).map(|n| n * 4 - 1).collect();
        for reverse in [false, true] {
            let mut points = divided_bars(3 * PX / 2);
            if reverse { points.reverse(); }
            let adjustment = fit(&mut points, &ends, &[1; 48], 16, (-4 * PX, 15 * PX), true, &mut None).unwrap();
            if reverse { points.reverse(); }
            assert!(adjustment.extra_width <= 3 * PX / 2);
            for (i, pair) in points.chunks_exact(8).enumerate() {
                for bar in pair.chunks_exact(4) {
                    assert_eq!(bar[0].y, (2 * i as Pos - 1) * PX);
                    assert_eq!(bar[2].y - bar[0].y, PX);
                }
            }
        }
    }

    fn thin_stack() -> (Vec<Vector>, Vec<i16>) {
        let mut points = divided_bars(96);
        for p in &mut points {
            if p.y % 96 == PX {
                p.y -= 36;
            }
            p.y -= PX + 8 * (p.y / 96);
        }
        // Short feet below the first bar and an upper component with room.
        for y in [-116, 880] {
            points.extend([
                Vector { x: PX, y },
                Vector { x: 2 * PX, y },
                Vector { x: 2 * PX, y: y + 8 },
                Vector { x: PX, y: y + 8 },
            ]);
        }
        (points, (1..=14).map(|n| n * 4 - 1).collect())
    }

    #[test]
    fn check_for_a_shared_column_across_all_bars() {
        for split in [false, true] {
            let (mut points, ends) = thin_stack();
            for (row, pair) in points[..48].chunks_exact_mut(8).enumerate() {
                let left = if split { 1 + 8 * (row % 2) as Pos } else { 5 };
                // Keep the second half out of the central area.
                for (p, x) in pair.iter_mut().zip([left, left+6, left+6, left, 0, 1, 1, 0]) {
                    p.x = x * PX;
                }
            }
            let mut trial = None;
            let fit = fit(&mut points, &ends, &[1; 56], 16, (-4 * PX, 15 * PX), false, &mut trial);
            assert!(fit.is_some());
            assert_eq!(trial.is_some_and(|t| t.disjoint), split);
        }
    }

    #[test]
    fn thin_stacks_keep_their_bottom_row_and_open_gaps_in_both_weights() {
        for (bold, width) in [(false, 36), (true, 46)] {
            let (mut points, ends) = thin_stack();
            let result = fit(&mut points, &ends, &[1; 56], 16, (-4 * PX, 15 * PX), bold, &mut None).unwrap();
            assert!(!result.raise);
            assert_eq!(points.iter().map(|p| p.y).min().unwrap().div_euclid(PX), -2);
            for (i, bar) in points[..48].chunks_exact(8).enumerate() {
                let center = (bar[0].y + bar[2].y) / 2;
                assert_eq!(center, -96 + i as Pos * 2 * PX);
                assert_eq!(bar[2].y - bar[0].y, width);
            }
        }
    }

    #[test]
    fn faint_top_overshoot_does_not_allow_a_second_visible_row() {
        let (mut points, ends) = thin_stack();
        for (i, pair) in points[..48].chunks_exact_mut(8).enumerate() {
            let bottom = 2 * PX + 116 * i as Pos;
            for bar in pair.chunks_exact_mut(4) {
                bar[0].y = bottom;
                bar[1].y = bottom;
                bar[2].y = bottom + 26;
                bar[3].y = bottom + 26;
            }
        }
        // A top tip protrudes by just four units into the next scanline.
        for p in &mut points[48..52] { p.y += 52; }
        for p in &mut points[52..] { p.y -= 52; }
        let result = fit(&mut points, &ends, &[1; 56], 16, (-4 * PX, 15 * PX), false, &mut None).unwrap();
        let lift = PX * Pos::from(result.raise);
        assert!(points.iter().all(|p| (-PX..=14 * PX).contains(&(p.y + lift))));
    }

    #[test]
    fn dense_lower_box_keeps_five_rows_for_the_upper_component() {
        let (mut points, ends) = thin_stack();
        for (i, pair) in points[..48].chunks_exact_mut(8).enumerate() {
            for p in pair { p.y -= 6 * i as Pos; }
        }
        // Four rows would leave an upper component visibly compressed.
        let mut short = points.clone();
        for p in &mut short[52..] { p.y -= 2 * PX; }
        let saved: Vec<_> = short.iter().map(|p| p.y).collect();
        let mut trial = None;
        assert!(fit(&mut short, &ends, &[1; 56], 16, (-4 * PX, 15 * PX), false, &mut trial).is_none());
        assert!(trial.is_none());
        assert!(short.iter().map(|p| p.y).eq(saved));

        let mut trial = None;
        let fit = fit(&mut points, &ends, &[1; 56], 16, (-4 * PX, 15 * PX), false, &mut trial);
        assert!(fit.is_some());
        assert!(trial.is_some_and(|t| t.extended.is_some()));
        assert!(points[54].y - points[42].y >= 5 * PX);
        assert_eq!(points[42].y - points[2].y, 10 * PX);
    }

    #[test]
    fn reject_thin_stack_without_room_above_before_mutating_points() {
        let (mut points, ends) = thin_stack();
        for p in &mut points[52..] {
            p.y -= 3 * PX;
        }
        let ys: Vec<_> = points.iter().map(|p| p.y).collect();
        assert!(fit(&mut points, &ends, &[1; 56], 16, (-4 * PX, 15 * PX), false, &mut None).is_none());
        assert!(points.iter().map(|p| p.y).eq(ys));
    }

    #[test]
    fn a_single_thin_pair_in_a_thick_stack_is_not_a_hairline_stack() {
        let mut points = divided_bars(96);
        for p in &mut points[..8] {
            if p.y == PX { p.y = 28; }
        }
        let ends: Vec<i16> = (1..=12).map(|n| n * 4 - 1).collect();
        assert!(fit(&mut points, &ends, &[1; 48], 16, (-4 * PX, 15 * PX), true, &mut None).is_none());
    }

    #[test]
    fn reject_sparse_short_and_clipped_stacks_before_mutating_points() {
        let ends: Vec<i16> = (1..=12).map(|n| n * 4 - 1).collect();
        for (step, count, top) in [(2 * PX, 12, 15), (96, 8, 15), (96, 12, 9)] {
            let mut points = divided_bars(step);
            points.truncate(count * 4);
            let ys: Vec<_> = points.iter().map(|p| p.y).collect();
            assert!(fit(&mut points, &ends[..count], &[1; 48], 16, (-4 * PX, top * PX), true, &mut None).is_none());
            assert!(points.iter().map(|p| p.y).eq(ys));
        }
    }
}
