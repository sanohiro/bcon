//! Generated symbols that fill or cross whole cells: Block Elements,
//! Powerline separators and Symbols for Legacy Computing (with its supplement).
use super::geometry::{block_strip, distance_to_segment, eighth};
use crate::constants::{LINE_THICKNESS_SCALE, SEXTANT_END, SEXTANT_START};

/// Octants from U+1CD00. Bits follow the digits in the names, row by row.
/// Unicode skips masks that other characters already cover.
const OCTANTS: [u8; 230] = {
    const COVERED: [usize; 26] = [
        0x00, 0x01, 0x02, 0x03, 0x05, 0x0a, 0x0f, 0x14, 0x28, 0x3f, 0x40, 0x50, 0x55,
        0x5a, 0x5f, 0x80, 0xa0, 0xa5, 0xaa, 0xaf, 0xc0, 0xf0, 0xf5, 0xfa, 0xfc, 0xff,
    ];
    let (mut table, mut mask, mut skipped) = ([0; 230], 0, 0);
    while mask < 256 {
        if skipped < COVERED.len() && COVERED[skipped] == mask {
            skipped += 1;
        } else {
            table[mask - skipped] = mask as u8;
        }
        mask += 1;
    }
    table
};

/// Rectangle edges in eighths of the cell: left, top, right, bottom.
type Eighths = (u32, u32, u32, u32);

fn solid(cp: u32) -> &'static [Eighths] {
    match cp {
        0x1fb7c => &[(0, 0, 1, 8), (1, 7, 8, 8)],
        0x1fb7d => &[(0, 0, 1, 8), (1, 0, 8, 1)],
        0x1fb7e => &[(7, 0, 8, 8), (0, 0, 7, 1)],
        0x1fb7f => &[(7, 0, 8, 8), (0, 7, 7, 8)],
        0x1fb80 => &[(0, 0, 8, 1), (0, 7, 8, 8)],
        0x1fb81 => &[(0, 0, 8, 1), (0, 2, 8, 3), (0, 4, 8, 5), (0, 7, 8, 8)],
        0x1fb82 => &[(0, 0, 8, 2)],
        0x1fb83 => &[(0, 0, 8, 3)],
        0x1fb84 => &[(0, 0, 8, 5)],
        0x1fb85 => &[(0, 0, 8, 6)],
        0x1fb86 => &[(0, 0, 8, 7)],
        0x1fb87 => &[(6, 0, 8, 8)],
        0x1fb88 => &[(5, 0, 8, 8)],
        0x1fb89 => &[(3, 0, 8, 8)],
        0x1fb8a => &[(2, 0, 8, 8)],
        0x1fb8b => &[(1, 0, 8, 8)],
        0x1fb91 => &[(0, 0, 8, 4)],
        0x1fb92 => &[(0, 4, 8, 8)],
        0x1fb94 => &[(4, 0, 8, 8)],
        0x1fb97 => &[(0, 2, 8, 4), (0, 6, 8, 8)],
        0x1fbe4 => &[(2, 0, 6, 4)],
        0x1fbe5 => &[(2, 4, 6, 8)],
        0x1fbe6 => &[(0, 2, 4, 6)],
        0x1fbe7 => &[(4, 2, 8, 6)],
        0x1cea0 => &[(4, 6, 8, 8)],
        0x1cea1 => &[(2, 6, 8, 8)],
        0x1cea2 => &[(0, 6, 6, 8)],
        0x1cea3 => &[(0, 6, 4, 8)],
        0x1cea4 => &[(0, 4, 2, 8)],
        0x1cea5 => &[(0, 2, 2, 8)],
        0x1cea6 => &[(0, 0, 2, 6)],
        0x1cea7 => &[(0, 0, 2, 4)],
        0x1cea8 => &[(0, 0, 4, 2)],
        0x1cea9 => &[(0, 0, 6, 2)],
        0x1ceaa => &[(2, 0, 8, 2)],
        0x1ceab => &[(4, 0, 8, 2)],
        0x1ceac => &[(6, 0, 8, 4)],
        0x1cead => &[(6, 0, 8, 6)],
        0x1ceae => &[(6, 2, 8, 8)],
        0x1ceaf => &[(6, 4, 8, 8)],
        _ => &[],
    }
}

/// Emit disjoint rectangles in cell coordinates with the share of the
/// foreground in them. Shared rounded edges keep adjacent parts complementary.
pub fn rects(cp: u32, w: f32, h: f32, mut rect: impl FnMut(f32, f32, f32, f32, f32)) {
    let edge = |length: f32, k: u32| match k { 0 => 0., 8 => length, _ => eighth(length, k) };
    let mut emit = |left: f32, top: f32, right: f32, bottom: f32, shade: f32| {
        if left < right && top < bottom {
            rect(left, top, right - left, bottom - top, shade);
        }
    };
    let mut part = |(left, top, right, bottom): Eighths, shade| {
        emit(edge(w, left), edge(h, top), edge(w, right), edge(h, bottom), shade);
    };
    match cp {
        0x2591..=0x2593 => part((0, 0, 8, 8), (cp - 0x2590) as f32 / 4.),
        0x2596..=0x259f => {
            const QUADRANTS: [u32; 10] = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14];
            grid(QUADRANTS[(cp - 0x2596) as usize], w, |row| edge(h, 4 * row), 2, emit);
        }
        0x2580..=0x259f => {
            let (x, y, width, height) = block_strip(cp, w, h);
            emit(x, y, x + width, y + height, 1.);
        }
        SEXTANT_START..=SEXTANT_END => {
            // Row-major masks omit space, left half (21), right half (42) and full block.
            let index = cp - SEXTANT_START;
            let mask = index + 1 + u32::from(index >= 20) + u32::from(index >= 40);
            grid(mask, w, |row| (h * row as f32 / 3.).round(), 3, emit);
        }
        0x1cd00..=0x1cde5 => {
            grid(OCTANTS[(cp - 0x1cd00) as usize].into(), w, |row| edge(h, 2 * row), 4, emit);
        }
        0x1cc21..=0x1cc2f => separated(cp - 0x1cc20, 2, w, h, emit),
        0x1ce51..=0x1ce8f => separated(cp - 0x1ce50, 3, w, h, emit),
        0x1ce90..=0x1ce9f => {
            let (col, row) = ((cp - 0x1ce90) % 4 * 2, (cp - 0x1ce90) / 4 * 2);
            part((col, row, col + 2, row + 2), 1.);
        }
        // Keep one pixel when a narrow cell rounds both edges to the same one.
        0x1fb70..=0x1fb75 => {
            let left = edge(w, cp - 0x1fb6f);
            emit(left, 0., edge(w, cp - 0x1fb6e).max(left + 1.), h, 1.);
        }
        0x1fb76..=0x1fb7b => {
            let top = edge(h, cp - 0x1fb75);
            emit(0., top, w, edge(h, cp - 0x1fb74).max(top + 1.), 1.);
        }
        0x1fb8c => part((0, 0, 4, 8), 0.5),
        0x1fb8d => part((4, 0, 8, 8), 0.5),
        0x1fb8e => part((0, 0, 8, 4), 0.5),
        0x1fb8f => part((0, 4, 8, 8), 0.5),
        0x1fb90 => part((0, 0, 8, 8), 0.5),
        0x1fb95 | 0x1fb96 => {
            // An even count continues the pattern in the row below.
            let rows = 2 * (2. * h / w).round().max(1.) as u32;
            for row in 0..rows {
                for col in (0..4).filter(|col| (row + col) % 2 == cp - 0x1fb95) {
                    let (x, y) = (|k| (w * k as f32 / 4.).round(), |k| (h * k as f32 / rows as f32).round());
                    emit(x(col), y(row), x(col + 1), y(row + 1), 1.);
                }
            }
        }
        // Triangular halves of ▒ with the same tone
        0x1fb9c..=0x1fb9f => {
            for row in 0..h as u32 {
                let down = (row as f32 + 0.5) / h;
                let split = (w * if matches!(cp, 0x1fb9c | 0x1fb9e) { 1. - down } else { down }).round();
                let (left, right) = if matches!(cp, 0x1fb9c | 0x1fb9f) { (0., split) } else { (split, w) };
                emit(left, row as f32, right, row as f32 + 1., 0.5);
            }
        }
        0x1fbce => emit(0., 0., (w * 2. / 3.).round(), h, 1.),
        0x1fbcf => emit(0., 0., (w / 3.).round(), h, 1.),
        _ => {
            for &r in solid(cp) { part(r, 1.); }
            match cp {
                0x1fb91 => part((0, 4, 8, 8), 0.5),
                0x1fb92 => part((0, 0, 8, 4), 0.5),
                0x1fb94 => part((0, 0, 4, 8), 0.5),
                _ => {}
            }
        }
    }
}

/// Two columns, at most one rectangle per row.
fn grid(mask: u32, w: f32, y: impl Fn(u32) -> f32, rows: u32, mut emit: impl FnMut(f32, f32, f32, f32, f32)) {
    let split = (w / 2.).round();
    for row in 0..rows {
        let (left, right) = match mask >> (2 * row) & 3 {
            1 => (0., split),
            2 => (split, w),
            3 => (0., w),
            _ => continue,
        };
        emit(left, y(row), right, y(row + 1), 1.);
    }
}

fn separated(mask: u32, rows: u32, w: f32, h: f32, mut emit: impl FnMut(f32, f32, f32, f32, f32)) {
    let gap = (w / 12.).floor().max(1.);
    let edge = |length: f32, k: u32, n: u32| (length * k as f32 / n as f32).round();
    for i in (0..2 * rows).filter(|i| mask >> i & 1 != 0) {
        let (col, row) = (i % 2, i / 2);
        emit(edge(w, col, 2) + gap, edge(h, row, rows) + gap,
            edge(w, col + 1, 2) - gap, edge(h, row + 1, rows) - gap, 1.);
    }
}

/// Symbols with diagonals or curves, drawn from a cached mask.
pub fn is_shape(cp: u32) -> bool {
    matches!(cp, 0xe0b0 | 0xe0b2 | 0xe0b4..=0xe0bf | 0x1fb68..=0x1fb6f | 0x1fb98..=0x1fb9b | 0x1fba0..=0x1fbae | 0x1fbd0..=0x1fbe3 | 0x1fbe8..=0x1fbef)
}

pub fn is_rects(cp: u32) -> bool {
    matches!(cp, 0x2580..=0x259f | SEXTANT_START..=SEXTANT_END | 0x1cc21..=0x1cc2f | 0x1cd00..=0x1cde5
        | 0x1ce51..=0x1ceaf | 0x1fb70..=0x1fb92 | 0x1fb94..=0x1fb97 | 0x1fb9c..=0x1fb9f | 0x1fbce..=0x1fbcf | 0x1fbe4..=0x1fbe7)
}

/// Lines through a 3 by 3 grid of points, numbered row by row.
fn lines(cp: u32) -> &'static [&'static [u8]] {
    match cp {
        0xe0b9 | 0xe0bf => &[b"08"],
        0xe0bb | 0xe0bd => &[b"26"],
        0x1fba0 => &[b"13"],
        0x1fba1 => &[b"15"],
        0x1fba2 => &[b"37"],
        0x1fba3 => &[b"57"],
        0x1fba4 => &[b"137"],
        0x1fba5 => &[b"157"],
        0x1fba6 => &[b"375"],
        0x1fba7 => &[b"315"],
        0x1fba8 => &[b"13", b"57"],
        0x1fba9 => &[b"15", b"37"],
        0x1fbaa => &[b"1573"],
        0x1fbab => &[b"1375"],
        0x1fbac => &[b"3157"],
        0x1fbad => &[b"5137"],
        0x1fbae => &[b"15731"],
        0x1fbd0 => &[b"56"],
        0x1fbd1 => &[b"23"],
        0x1fbd2 => &[b"05"],
        0x1fbd3 => &[b"38"],
        0x1fbd4 => &[b"07"],
        0x1fbd5 => &[b"18"],
        0x1fbd6 => &[b"27"],
        0x1fbd7 => &[b"16"],
        0x1fbd8 => &[b"042"],
        0x1fbd9 => &[b"248"],
        0x1fbda => &[b"648"],
        0x1fbdb => &[b"046"],
        0x1fbdc => &[b"072"],
        0x1fbdd => &[b"238"],
        0x1fbde => &[b"618"],
        0x1fbdf => &[b"056"],
        _ => &[],
    }
}

/// Fraction of a cell pixel covered by a shape.
pub fn shape_coverage(cp: u32, w: u32, h: u32, x: u32, y: u32) -> f32 {
    let (w, h) = (w as f32, h as f32);
    let half = (h * LINE_THICKNESS_SCALE).clamp(1., 2.).round() / 2.;
    let inside = |x: f32, y: f32| {
        let (u, v) = (x / w - 0.5, y / h - 0.5);
        let circle = |cx: f32, cy: f32| ((x - cx * w).powi(2) + (y - cy * h).powi(2)).sqrt() - w.min(h) / 2.;
        match cp {
            // Powerline separators and half cell triangles
            0xe0b0 => x / w <= 1. - 2. * v.abs(),
            0xe0b2 => x / w >= 2. * v.abs(),
            0xe0b4..=0xe0b7 => {
                let x = if cp < 0xe0b6 { x } else { w - x };
                let ellipse = |a: f32, b: f32| (x / a).powi(2) + ((y - h / 2.) / b).powi(2) <= 1.;
                ellipse(w, h / 2.) && (cp % 2 == 0 || !ellipse(w - 2. * half, h / 2. - 2. * half))
            }
            0xe0b8 => u < v,
            0xe0ba => u + v > 0.,
            0xe0bc => u + v < 0.,
            0xe0be => u > v,
            0x1fb68 => u >= -v.abs(),
            0x1fb69 => v >= -u.abs(),
            0x1fb6a => u <= v.abs(),
            0x1fb6b => v <= u.abs(),
            0x1fb6c => u < -v.abs(),
            0x1fb6d => v < -u.abs(),
            0x1fb6e => u > v.abs(),
            0x1fb6f => v > u.abs(),
            0x1fb9a => v.abs() > u.abs(),
            0x1fb9b => u.abs() > v.abs(),
            // Stripes repeat a whole number of times per cell and join across cells.
            0x1fb98 | 0x1fb99 => {
                let stride = w / (w / (4. * half)).floor().max(1.);
                let along = if cp == 0x1fb98 { x - y * w / h } else { x + y * w / h };
                let offset = along - (along / stride).round() * stride;
                offset.abs() * h / w.hypot(h) <= half
            }
            0x1fbe0..=0x1fbe3 | 0x1fbe8..=0x1fbef => {
                let (cx, cy) = match cp {
                    0x1fbe0 | 0x1fbe8 => (0.5, 0.),
                    0x1fbe1 | 0x1fbe9 => (1., 0.5),
                    0x1fbe2 | 0x1fbea => (0.5, 1.),
                    0x1fbe3 | 0x1fbeb => (0., 0.5),
                    0x1fbec => (1., 0.),
                    0x1fbed => (0., 1.),
                    0x1fbee => (1., 1.),
                    _ => (0., 0.),
                };
                let d = circle(cx, cy);
                d <= 0. && (cp >= 0x1fbe8 || d >= -2. * half)
            }
            _ => lines(cp).iter().any(|line| line.windows(2).any(|ends| {
                let [(ax, ay), (bx, by)] = [ends[0], ends[1]].map(|p| {
                    let p = p - b'0';
                    (f32::from(p % 3) * w / 2., f32::from(p / 3) * h / 2.)
                });
                distance_to_segment(x, y, ax, ay, bx, by) <= half
            })),
        }
    };
    (0..64).filter(|i| {
        inside(x as f32 + ((i % 8) as f32 + 0.5) / 8., y as f32 + ((i / 8) as f32 + 0.5) / 8.)
    }).count() as f32 / 64.
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(cp: u32, w: usize, h: usize) -> Vec<f32> {
        let mut pixels = vec![0.; w * h];
        rects(cp, w as f32, h as f32, |x, y, width, height, shade| {
            assert!(width > 0. && height > 0. && shade > 0.);
            assert!(x >= 0. && y >= 0. && x + width <= w as f32 && y + height <= h as f32);
            for j in y as usize..(y + height) as usize {
                for i in x as usize..(x + width) as usize {
                    assert_eq!(std::mem::replace(&mut pixels[j * w + i], shade), 0., "U+{cp:X} overlaps");
                }
            }
        });
        pixels
    }

    const CELLS: [(usize, usize); 4] = [(7, 16), (8, 17), (10, 20), (12, 25)];

    #[test]
    fn quadrants_match_their_names() {
        // Unicode names of U+2596 to U+259F: upper left, upper right, lower left, lower right.
        let names = ["  L ", "   R", "l   ", "l LR", "l  R", "lrL ", "lr R", " r  ", " rL ", " rLR"];
        for (cp, name) in (0x2596..).zip(names) {
            for (w, h) in CELLS {
                for (i, filled) in pixels(cp, w, h).into_iter().enumerate() {
                    let quadrant = usize::from(i % w >= w.div_ceil(2)) + 2 * usize::from(i / w >= h.div_ceil(2));
                    assert_eq!(filled != 0., name.as_bytes()[quadrant] != b' ', "U+{cp:X} at {i}");
                }
            }
        }
        for (cp, shade) in [(0x2591, 0.25), (0x2592, 0.5), (0x2593, 0.75), (0x2588, 1.)] {
            assert!(pixels(cp, 10, 20).iter().all(|&p| p == shade));
        }
    }

    #[test]
    fn sextant_masks_cover_exactly_the_selected_pixels() {
        let masks = (1..63).filter(|&bits| bits != 0b010101 && bits != 0b101010);
        for (cp, bits) in (SEXTANT_START..=SEXTANT_END).zip(masks) {
            for (w, h) in [(1, 1), (2, 3), (7, 16), (10, 20), (12, 25)] {
                for (i, filled) in pixels(cp, w, h).into_iter().enumerate() {
                    let col = usize::from(i % w >= w.div_ceil(2));
                    let row = (6 * (i / w) + 3) / (2 * h);
                    assert_eq!(filled != 0., bits & (1 << (2 * row + col)) != 0, "U+{cp:X} at {i}");
                }
            }
        }
    }

    #[test]
    fn octants_line_up_with_the_characters_they_complement() {
        // BLOCK OCTANT-3, -23, -78 plus the last two names in the block.
        assert_eq!(OCTANTS[..3], [0x04, 0x06, 0x07]);
        assert_eq!(OCTANTS[228..], [0xfd, 0xfe]);
        assert!(OCTANTS.windows(2).all(|pair| pair[0] < pair[1]));
        let find = |mask| 0x1cd00 + OCTANTS.iter().position(|&m| m == mask).unwrap() as u32;
        for (w, h) in CELLS {
            // The union of complementary masks fills the cell exactly once.
            for mask in OCTANTS.into_iter().filter(|m| OCTANTS.contains(&!m)) {
                let (a, b) = (pixels(find(mask), w, h), pixels(find(!mask), w, h));
                assert!(a.iter().zip(&b).all(|(a, b)| a + b == 1.));
            }
            // -1234 is the upper half and -12 the upper quarter.
            let upper: Vec<_> = pixels(find(0x07), w, h).iter().zip(pixels(find(0x0b), w, h))
                .map(|(a, b)| a.max(b)).collect();
            assert_eq!(upper, pixels(0x2580, w, h));
            let quarter: Vec<_> = pixels(find(0x07), w, h).iter().zip(pixels(find(0x0b), w, h))
                .map(|(a, b)| a.min(b)).collect();
            assert_eq!(quarter, pixels(0x1fb82, w, h));
        }
    }

    #[test]
    fn every_symbol_draws_something_inside_its_cell() {
        for cp in (0x2580..=0x259f).chain(0xe0b0..=0xe0bf).chain(0x1cc00..=0x1ceff).chain(0x1fb00..=0x1fbff) {
            assert!(!(is_rects(cp) && is_shape(cp)));
            for (w, h) in CELLS {
                if is_rects(cp) {
                    assert!(pixels(cp, w, h).iter().any(|&p| p > 0.), "U+{cp:X}");
                } else if is_shape(cp) {
                    let total: f32 = (0..w * h)
                        .map(|i| shape_coverage(cp, w as u32, h as u32, (i % w) as u32, (i / w) as u32)).sum();
                    assert!(total > 1. && total < (w * h) as f32, "U+{cp:X}");
                }
            }
        }
        for (w, h) in CELLS {
            let board = pixels(0x1fb95, w, h);
            assert!((0..w).all(|x| board[x] != board[(h - 1) * w + x]), "{w}x{h}");
        }
        // Three quarters plus the missing quarter.
        for (rest, quarter) in [(0x1fb68, 0x1fb6c), (0x1fb69, 0x1fb6d), (0x1fb6a, 0x1fb6e), (0x1fb6b, 0x1fb6f)] {
            for i in 0..200 {
                let sum: f32 = [rest, quarter].iter().map(|&cp| shape_coverage(cp, 10, 20, i % 10, i / 10)).sum();
                assert_eq!(sum, 1.);
            }
        }
    }
}
