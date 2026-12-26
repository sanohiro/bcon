//! Widen a narrow gap between disconnected parts of a Han glyph only
//! when both sets of vertical edges become better aligned to the grid.
use super::{Pos, Vector, PX};

const STEP: Pos = PX / 8;

// For a long vertical edge at fraction f of a pixel, f * (1 - f)
// measures how much of the edge is split between neighboring columns.
fn split(x: Pos) -> Pos {
    let f = x.rem_euclid(PX);
    f * (PX - f)
}

pub(super) fn separate(
    points: &mut [Vector],
    ends: &[i16],
    tags: &[std::ffi::c_char],
    em: Pos,
    phase: Pos,
) {
    let mut spans = [(0, 0); 40];
    if ends.len() > spans.len() {
        return;
    }
    let spans = &mut spans[..ends.len()];
    let mut start = 0;
    for (span, &end) in spans.iter_mut().zip(ends) {
        let mut lo = em * PX;
        let mut hi = 0;
        for p in &points[start..=end as usize] {
            let x = p.x - phase;
            lo = lo.min(x);
            hi = hi.max(x);
        }
        *span = (lo, hi);
        start = end as usize + 1;
    }
    // Include control points. A split in the projection cannot pass
    // through any contour, even if it contains off-curve points.
    spans.sort_unstable();
    let Some(&(left, mut right)) = spans.first() else {
        return;
    };
    let mut seam = None;
    for &(lo, hi) in &spans[1..] {
        if lo > right && right >= em * PX / 4 && lo <= em * PX * 3 / 4 {
            if seam.is_some() || lo - right >= PX {
                return;
            }
            seam = Some(right + phase);
        }
        right = right.max(hi);
    }
    let Some(seam) = seam else { return };
    if left < STEP || right > em * PX - STEP {
        return;
    }
    // Keep the same columns at the outer edges.
    if (left + phase).rem_euclid(PX) < STEP || (right + phase - 1).rem_euclid(PX) >= PX - STEP {
        return;
    }
    let mut length = [0; 2];
    let mut gain = [0; 2];
    start = 0;
    for &end in ends {
        let mut j = end as usize;
        for i in start..=end as usize {
            let (p, q) = (points[j], points[i]);
            let h = (p.y - q.y).abs();
            if p.x == q.x && h >= PX && tags[i] & tags[j] & 1 != 0 {
                let side = usize::from(p.x > seam);
                let delta = if side == 0 { -STEP } else { STEP };
                length[side] += h;
                gain[side] += h * (split(p.x) - split(p.x + delta));
            }
            j = i;
        }
        start = end as usize + 1;
    }
    // Require at least three pixels of support and a clear reduction in
    // split coverage on each side. Shift whole parts without stretching.
    if (0..2).all(|i| length[i] >= 3 * PX && gain[i] > length[i] * 64) {
        for p in points {
            p.x += if p.x <= seam { -STEP } else { STEP };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(l: Pos, r: Pos) -> [Vector; 8] {
        let mut shape = [Vector { x: 0, y: 0 }; 8];
        for (contour, (start, end)) in shape
            .chunks_exact_mut(4)
            .zip([(l + PX, l + 7 * PX), (r + 8 * PX, r + 15 * PX)])
        {
            for (p, (x, y)) in
                contour
                    .iter_mut()
                    .zip([(start, 0), (end, 0), (end, 5 * PX), (start, 5 * PX)])
            {
                *p = Vector { x, y };
            }
        }
        shape
    }

    #[test]
    fn both_sides_gain_without_changing_size_or_occupied_columns() {
        for phase in [0, 21, 43] {
            let original = pair(16, -16);
            let mut points = original;
            separate(&mut points, &[3, 7], &[1; 8], 16, phase);
            for (i, (a, b)) in original.iter().zip(&points).enumerate() {
                assert_eq!(b.x - a.x, if i < 4 { -STEP } else { STEP });
                assert_eq!(b.x / PX, a.x / PX);
                assert_eq!(b.y, a.y);
            }
            points.rotate_left(4);
            let mut reversed = original;
            reversed.rotate_left(4);
            separate(&mut reversed, &[3, 7], &[1; 8], 16, phase);
            assert_eq!(points, reversed);
        }
    }

    #[test]
    fn reject_overlap_wide_gaps_asymmetric_gain_and_overhang() {
        for original in [
            pair(40, -40),
            pair(48, 16),
            pair(16, 0),
            pair(4, -16),
            pair(16, -4),
        ] {
            let mut points = original;
            separate(&mut points, &[3, 7], &[1; 8], 16, 0);
            assert_eq!(points, original);
        }
        let mut points = pair(16, -16);
        separate(&mut points, &[3, 7], &[0; 8], 16, 0);
        assert_eq!(points, pair(16, -16));
    }
}
