//! Align long stacks of horizontal strokes in a native bold Han face.
use super::{Fit, Pos, Vector, PX};

pub(super) fn fit(
    points: &mut [Vector],
    ends: &[i16],
    tags: &[std::ffi::c_char],
    em: Pos,
    bounds: (Pos, Pos),
) -> Option<Fit> {
    // A vertical stroke often splits a horizontal edge into two short
    // segments. Combine their lengths only at the same height and winding.
    let mut edges = [(0, 0); 48];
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
                && a.x.min(b.x) < em * PX * 3 / 5 && a.x.max(b.x) > em * PX * 2 / 5
            {
                if let Some(edge) = edges[..n].iter_mut().find(|e| e.0 == a.y && (e.1 > 0) == (dx > 0)) {
                    edge.1 += dx;
                } else {
                    *edges.get_mut(n)? = (a.y, dx);
                    n += 1;
                }
            }
            prev = i;
        }
        start = end as usize + 1;
    }
    if n < 10 || area == 0 { return None; }
    let mut bars = [(0, 0); 16];
    let mut count = 0;
    let min_edge = em * PX * 3 / 10;
    edges[..n].sort_unstable();
    for (i, &(bottom, dx)) in edges[..n].iter().enumerate() {
        if (dx > 0) != (area > 0) || dx.abs() < min_edge { continue; }
        if count > 0 && bars[count - 1].1 >= bottom { continue; }
        let Some(&(top, _)) = edges[i + 1..n].iter().find(|&&(y, width)| {
            (PX / 2..=108).contains(&(y - bottom)) && (width > 0) != (dx > 0) && width.abs() >= min_edge
        }) else { continue; };
        *bars.get_mut(count)? = (bottom, top);
        count += 1;
    }
    let center = |&(bottom, top): &(Pos, Pos)| (bottom + top) / 2;
    for run in bars[..count].chunk_by(|a, b| (3 * PX / 4..=9 * PX / 4).contains(&(center(b) - center(a)))) {
        if run.len() < 5 { continue; }
        let last = run.len() - 1;
        let (low, high) = (center(&run[0]), center(&run[last]));
        let radius = last as Pos * PX;
        if high - low > 2 * radius - PX / 4 { continue; }
        // Bias a near tie upwards to keep the lower edge close to the baseline.
        let target = ((low + high) / 2 + PX / 4).div_euclid(PX) * PX + PX / 2 - radius;
        let top = target + 2 * radius;
        if (target - low).abs().max((top - high).abs()) > 5 * PX / 2 { continue; }
        let min = points.iter().map(|p| p.y).min()?;
        let max = points.iter().map(|p| p.y).max()?;
        // Retain roughly one pixel of ink per stroke, with an open row
        // between them. Interpolate joins and stems monotonically.
        let half = |i: usize| ((run[i].1 - run[i].0) / 2).clamp(30, 36);
        let outside = |shift: Pos, room: Pos, dist: Pos| {
            let outer = shift.clamp(-PX, PX.min(room.max(0)));
            let span = (2 * PX).max((shift - outer).abs() + PX / 2);
            shift + (outer - shift) * dist.min(span) / span
        };
        let remap = |y: Pos| {
            if y <= run[0].0 {
                let base = target - half(0);
                if run[0].0 - min <= PX / 2 { return base; }
                return y - outside(run[0].0 - base, min - bounds.0, run[0].0 - y);
            }
            for (i, &(lo, hi)) in run.iter().enumerate() {
                let middle = target + 2 * PX * i as Pos;
                if y <= hi {
                    return middle - half(i) + (y - lo) * 2 * half(i) / (hi - lo);
                }
                if i < last && y < run[i + 1].0 {
                    let gap = 2 * PX - half(i) - half(i + 1);
                    return middle + half(i) + (y - hi) * gap / (run[i + 1].0 - hi);
                }
            }
            y + outside(top + half(last) - run[last].1, bounds.1 - max, y - run[last].1)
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
    fn split_strokes_align_together_in_either_winding() {
        let ends: Vec<i16> = (1..=12).map(|n| n * 4 - 1).collect();
        for reverse in [false, true] {
            let mut points = divided_bars(3 * PX / 2);
            if reverse { points.reverse(); }
            let adjustment = fit(&mut points, &ends, &[1; 48], 16, (-4 * PX, 15 * PX)).unwrap();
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

    #[test]
    fn reject_sparse_short_and_clipped_stacks_before_mutating_points() {
        let ends: Vec<i16> = (1..=12).map(|n| n * 4 - 1).collect();
        for (step, count, top) in [(2 * PX, 12, 15), (96, 8, 15), (96, 12, 9)] {
            let mut points = divided_bars(step);
            points.truncate(count * 4);
            let ys: Vec<_> = points.iter().map(|p| p.y).collect();
            assert!(fit(&mut points, &ends[..count], &[1; 48], 16, (-4 * PX, top * PX)).is_none());
            assert!(points.iter().map(|p| p.y).eq(ys));
        }
    }
}
