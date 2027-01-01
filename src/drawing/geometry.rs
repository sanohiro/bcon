//! Geometric primitives for anti-aliased rendering
//!
//! Distances and cell subdivisions shared by the generated symbols.

/// Calculate shortest distance from point P to line segment AB.
///
/// Used for anti-aliased outline rendering of powerline triangle shapes.
///
/// # Algorithm
/// Uses point-to-line projection to find the closest point on segment AB:
///
/// 1. Compute vectors: v = B - A (segment direction), w = P - A (point offset)
/// 2. Project P onto infinite line AB: t = dot(v, w) / dot(v, v)
/// 3. Clamp t to [0, 1] to stay within segment
/// 4. Return distance from P to the clamped projection point
///
/// # Geometric Cases
/// - t < 0 (c1 <= 0): Point projects before segment start A → return |PA|
/// - t > 1 (c2 <= c1): Point projects after segment end B → return |PB|
/// - 0 <= t <= 1: Point projects within segment → return perpendicular distance
///
/// # Arguments
/// * `px`, `py` - Point coordinates
/// * `ax`, `ay` - Segment start (A)
/// * `bx`, `by` - Segment end (B)
///
/// # Reference
/// <https://en.wikipedia.org/wiki/Distance_from_a_point_to_a_line>
#[inline]
pub fn distance_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let vx = bx - ax; // Segment direction vector
    let vy = by - ay;
    let wx = px - ax; // Vector from segment start to point
    let wy = py - ay;

    // c1 = dot(v, w): projection of w onto v (unnormalized)
    let c1 = vx * wx + vy * wy;
    if c1 <= 0.0 {
        // Point projects before segment start: closest point is A
        return (wx * wx + wy * wy).sqrt();
    }

    // c2 = dot(v, v) = |v|²: squared length of segment
    let c2 = vx * vx + vy * vy;
    if c2 <= c1 {
        // Point projects after segment end: closest point is B
        let dx = px - bx;
        let dy = py - by;
        return (dx * dx + dy * dy).sqrt();
    }

    // Point projects within segment: compute perpendicular distance
    // t = c1 / c2 is the normalized projection parameter (0 <= t <= 1)
    let t = c1 / c2;
    let proj_x = ax + t * vx;
    let proj_y = ay + t * vy;
    let dx = px - proj_x;
    let dy = py - proj_y;
    (dx * dx + dy * dy).sqrt()
}

/// Position of an interior boundary. Keep both edge strips visible whenever
/// the cell can accommodate two distinct pixels.
pub(super) fn eighth(length: f32, k: u32) -> f32 {
    let edge = (length * k as f32 / 8.).round();
    if length >= 2. {
        edge.clamp(1., length - 1.)
    } else {
        edge
    }
}

/// Solid horizontal and vertical strips, with the same split for opposite sides.
pub(super) fn block_strip(cp: u32, w: f32, h: f32) -> (f32, f32, f32, f32) {
    match cp {
        0x2580 => (0., 0., w, eighth(h, 4)),
        0x2581..=0x2587 => {
            let y = eighth(h, 0x2588 - cp);
            (0., y, w, h - y)
        }
        0x2588 => (0., 0., w, h),
        0x2589..=0x258f => (0., 0., eighth(w, 0x2590 - cp), h),
        0x2590 | 0x2595 => {
            let x = eighth(w, if cp == 0x2590 { 4 } else { 7 });
            (x, 0., w - x, h)
        }
        0x2594 => (0., 0., w, eighth(h, 1)),
        _ => unreachable!("not a block strip"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_distance_to_segment() {
        // Point directly on segment
        assert!((distance_to_segment(0.5, 0.0, 0.0, 0.0, 1.0, 0.0)).abs() < 1e-6);

        // Point above segment midpoint
        let d = distance_to_segment(0.5, 1.0, 0.0, 0.0, 1.0, 0.0);
        assert!((d - 1.0).abs() < 1e-6);

        // Point at segment start
        assert!((distance_to_segment(0.0, 0.0, 0.0, 0.0, 1.0, 0.0)).abs() < 1e-6);
    }

    #[test]
    fn block_steps_are_even_and_complementary() {
        for len in 2..=512 {
            let n = len as f32;
            let strip = |cp| block_strip(cp, n, n);
            for (a, b) in [(0x2580, 0x2584), (0x2594, 0x2587)] {
                assert_eq!(strip(a).3, strip(b).1);
                assert_eq!(strip(a).3 + strip(b).3, n);
            }
            for (a, b) in [(0x258c, 0x2590), (0x2589, 0x2595)] {
                assert_eq!(strip(a).2, strip(b).0);
                assert_eq!(strip(a).2 + strip(b).2, n);
            }
            assert!(strip(0x2581).3 >= 1. && strip(0x258f).2 >= 1.);
            assert!(strip(0x2594).3 >= 1. && strip(0x2595).2 >= 1.);
            let mut prev = [0., 0.];
            for k in 1..=8 {
                let sizes = [strip(0x2580 + k).3, strip(0x2590 - k).2];
                for i in 0..2 {
                    let step = sizes[i] - prev[i];
                    assert!(step == (n / 8.).floor() || step == (n / 8.).ceil());
                }
                prev = sizes;
            }
            assert_eq!(prev, [n, n]);
        }
    }
}
