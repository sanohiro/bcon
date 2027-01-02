//! Branch symbols (U+F5D0 to U+F60D) for commit graphs, introduced by kitty.
//! They continue the light lines and arcs of the box drawing characters.
use crate::constants::LINE_THICKNESS_SCALE;

pub const START: u32 = 0xf5d0;
pub const END: u32 = 0xf60d;

const VERTICAL: u8 = 1;
const HORIZONTAL: u8 = 2;
// Arcs named by the two edges they connect
const DOWN_RIGHT: u8 = 4;
const DOWN_LEFT: u8 = 8;
const UP_RIGHT: u8 = 16;
const UP_LEFT: u8 = 32;

/// Lines from U+F5D6
const LINES: [u8; 24] = [
    DOWN_RIGHT,
    DOWN_LEFT,
    UP_RIGHT,
    UP_LEFT,
    VERTICAL | UP_RIGHT,
    VERTICAL | DOWN_RIGHT,
    UP_RIGHT | DOWN_RIGHT,
    VERTICAL | UP_LEFT,
    VERTICAL | DOWN_LEFT,
    UP_LEFT | DOWN_LEFT,
    HORIZONTAL | DOWN_LEFT,
    HORIZONTAL | DOWN_RIGHT,
    DOWN_RIGHT | DOWN_LEFT,
    HORIZONTAL | UP_LEFT,
    HORIZONTAL | UP_RIGHT,
    UP_RIGHT | UP_LEFT,
    VERTICAL | UP_LEFT | UP_RIGHT,
    VERTICAL | DOWN_LEFT | DOWN_RIGHT,
    HORIZONTAL | DOWN_LEFT | UP_LEFT,
    HORIZONTAL | UP_RIGHT | DOWN_RIGHT,
    VERTICAL | UP_LEFT | DOWN_RIGHT,
    VERTICAL | UP_RIGHT | DOWN_LEFT,
    HORIZONTAL | UP_LEFT | DOWN_RIGHT,
    HORIZONTAL | UP_RIGHT | DOWN_LEFT,
];

const UP: u8 = 1;
const RIGHT: u8 = 2;
const DOWN: u8 = 4;
const LEFT: u8 = 8;

/// Arms of the commit circles from U+F5EE. Each comes filled, then hollow.
const NODES: [u8; 16] = [
    0,
    RIGHT,
    LEFT,
    LEFT | RIGHT,
    DOWN,
    UP,
    UP | DOWN,
    RIGHT | DOWN,
    LEFT | DOWN,
    UP | RIGHT,
    UP | LEFT,
    UP | DOWN | RIGHT,
    UP | DOWN | LEFT,
    DOWN | LEFT | RIGHT,
    UP | LEFT | RIGHT,
    UP | DOWN | LEFT | RIGHT,
];

/// Fraction of a cell pixel covered by the symbol.
pub fn coverage(cp: u32, w: u32, h: u32, x: u32, y: u32) -> f32 {
    let (w, h, x, y) = (w as f32, h as f32, x as f32 + 0.5, y as f32 + 0.5);
    let t = (h * LINE_THICKNESS_SCALE).clamp(1., 2.).round();
    let center = |length: f32| ((length - t) / 2.).round() + t / 2.;
    let (dx, dy) = (x - center(w), y - center(h));
    let line = |offset: f32| f32::from(offset.abs() < t / 2.);
    match cp - START {
        0 => line(dy),
        1 => line(dx),
        2 => line(dy) * (1. - x / w),
        3 => line(dy) * (x / w),
        4 => line(dx) * (1. - y / h),
        5 => line(dx) * (y / h),
        i @ 6..=29 => {
            let parts = LINES[i as usize - 6];
            let radius = ((w.min(h) - 2.) / 2.).max(0.5);
            let arc = |part, sx: f32, sy: f32| {
                if parts & part == 0 || sy * dy < -t { return 0.; }
                crate::cell_ink::corner_coverage(sx * dx, sy * dy, radius, t)
            };
            [
                f32::from(parts & VERTICAL != 0) * line(dx),
                f32::from(parts & HORIZONTAL != 0) * line(dy),
                arc(DOWN_RIGHT, 1., 1.),
                arc(DOWN_LEFT, -1., 1.),
                arc(UP_RIGHT, 1., -1.),
                arc(UP_LEFT, -1., -1.),
            ].into_iter().fold(0., f32::max)
        }
        i => {
            let arms = NODES[(i as usize - 30) / 2];
            let radius = center(w).min(center(h)).min(w - center(w)).min(h - center(h));
            let distance = dx.hypot(dy);
            let disk = |radius: f32| (radius - distance + 0.5).clamp(0., 1.);
            let circle = if i % 2 == 0 { disk(radius) } else { disk(radius) - disk(radius - t) };
            let arm = |side, along: f32, across| {
                f32::from(arms & side != 0 && along > radius - t) * line(across)
            };
            [circle, arm(UP, -dy, dx), arm(RIGHT, dx, dy), arm(DOWN, dy, dx), arm(LEFT, -dx, dy)]
                .into_iter().fold(0., f32::max)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_connect_exactly_the_edges_they_name() {
        for (w, h) in [(7, 16), (8, 17), (10, 20), (12, 25), (17, 35)] {
            for cp in START + 6..=END {
                let ink = |x, y| coverage(cp, w, h, x, y) > 0.9;
                let edges = [
                    (0..w).any(|x| ink(x, 0)), (0..h).any(|y| ink(w - 1, y)),
                    (0..w).any(|x| ink(x, h - 1)), (0..h).any(|y| ink(0, y)),
                ];
                let index = (cp - START - 6) as usize;
                let expected = if let Some(parts) = LINES.get(index) {
                    let any = |mask| parts & mask != 0;
                    [any(VERTICAL | UP_LEFT | UP_RIGHT), any(HORIZONTAL | UP_RIGHT | DOWN_RIGHT),
                     any(VERTICAL | DOWN_LEFT | DOWN_RIGHT), any(HORIZONTAL | UP_LEFT | DOWN_LEFT)]
                } else {
                    let arms = NODES[(index - 24) / 2];
                    // The circle itself may touch the sides of narrow cells.
                    if [LEFT, RIGHT].iter().any(|side| arms & side == 0) {
                        assert_eq!([edges[0], edges[2]], [arms & UP != 0, arms & DOWN != 0], "U+{cp:X} {w}x{h}");
                        continue;
                    }
                    [arms & UP != 0, true, arms & DOWN != 0, true]
                };
                assert_eq!(edges, expected, "U+{cp:X} {w}x{h}");
            }
        }
    }
}
