//! Straight box strokes. Dashes, diagonals and arcs have separate paths.

const DOUBLE: u8 = 3;

// Unicode Box Drawing arms in left, right, up, down order.
// 0 = absent, 1 = light or single, 2 = heavy, 3 = double.
fn arms(ch: char) -> Option<[u8; 4]> {
    Some(match ch {
        '─' => [1, 1, 0, 0],
        '━' => [2, 2, 0, 0],
        '│' => [0, 0, 1, 1],
        '┃' => [0, 0, 2, 2],
        '┌' => [0, 1, 0, 1],
        '┍' => [0, 2, 0, 1],
        '┎' => [0, 1, 0, 2],
        '┏' => [0, 2, 0, 2],
        '┐' => [1, 0, 0, 1],
        '┑' => [2, 0, 0, 1],
        '┒' => [1, 0, 0, 2],
        '┓' => [2, 0, 0, 2],
        '└' => [0, 1, 1, 0],
        '┕' => [0, 2, 1, 0],
        '┖' => [0, 1, 2, 0],
        '┗' => [0, 2, 2, 0],
        '┘' => [1, 0, 1, 0],
        '┙' => [2, 0, 1, 0],
        '┚' => [1, 0, 2, 0],
        '┛' => [2, 0, 2, 0],
        '├' => [0, 1, 1, 1],
        '┝' => [0, 2, 1, 1],
        '┞' => [0, 1, 2, 1],
        '┟' => [0, 1, 1, 2],
        '┠' => [0, 1, 2, 2],
        '┡' => [0, 2, 2, 1],
        '┢' => [0, 2, 1, 2],
        '┣' => [0, 2, 2, 2],
        '┤' => [1, 0, 1, 1],
        '┥' => [2, 0, 1, 1],
        '┦' => [1, 0, 2, 1],
        '┧' => [1, 0, 1, 2],
        '┨' => [1, 0, 2, 2],
        '┩' => [2, 0, 2, 1],
        '┪' => [2, 0, 1, 2],
        '┫' => [2, 0, 2, 2],
        '┬' => [1, 1, 0, 1],
        '┭' => [2, 1, 0, 1],
        '┮' => [1, 2, 0, 1],
        '┯' => [2, 2, 0, 1],
        '┰' => [1, 1, 0, 2],
        '┱' => [2, 1, 0, 2],
        '┲' => [1, 2, 0, 2],
        '┳' => [2, 2, 0, 2],
        '┴' => [1, 1, 1, 0],
        '┵' => [2, 1, 1, 0],
        '┶' => [1, 2, 1, 0],
        '┷' => [2, 2, 1, 0],
        '┸' => [1, 1, 2, 0],
        '┹' => [2, 1, 2, 0],
        '┺' => [1, 2, 2, 0],
        '┻' => [2, 2, 2, 0],
        '┼' => [1, 1, 1, 1],
        '┽' => [2, 1, 1, 1],
        '┾' => [1, 2, 1, 1],
        '┿' => [2, 2, 1, 1],
        '╀' => [1, 1, 2, 1],
        '╁' => [1, 1, 1, 2],
        '╂' => [1, 1, 2, 2],
        '╃' => [2, 1, 2, 1],
        '╄' => [1, 2, 2, 1],
        '╅' => [2, 1, 1, 2],
        '╆' => [1, 2, 1, 2],
        '╇' => [2, 2, 2, 1],
        '╈' => [2, 2, 1, 2],
        '╉' => [2, 1, 2, 2],
        '╊' => [1, 2, 2, 2],
        '╋' => [2, 2, 2, 2],
        '═' => [3, 3, 0, 0],
        '║' => [0, 0, 3, 3],
        '╒' => [0, 3, 0, 1],
        '╓' => [0, 1, 0, 3],
        '╔' => [0, 3, 0, 3],
        '╕' => [3, 0, 0, 1],
        '╖' => [1, 0, 0, 3],
        '╗' => [3, 0, 0, 3],
        '╘' => [0, 3, 1, 0],
        '╙' => [0, 1, 3, 0],
        '╚' => [0, 3, 3, 0],
        '╛' => [3, 0, 1, 0],
        '╜' => [1, 0, 3, 0],
        '╝' => [3, 0, 3, 0],
        '╞' => [0, 3, 1, 1],
        '╟' => [0, 1, 3, 3],
        '╠' => [0, 3, 3, 3],
        '╡' => [3, 0, 1, 1],
        '╢' => [1, 0, 3, 3],
        '╣' => [3, 0, 3, 3],
        '╤' => [3, 3, 0, 1],
        '╥' => [1, 1, 0, 3],
        '╦' => [3, 3, 0, 3],
        '╧' => [3, 3, 1, 0],
        '╨' => [1, 1, 3, 0],
        '╩' => [3, 3, 3, 0],
        '╪' => [3, 3, 1, 1],
        '╫' => [1, 1, 3, 3],
        '╬' => [3, 3, 3, 3],
        '╴' => [1, 0, 0, 0],
        '╵' => [0, 0, 1, 0],
        '╶' => [0, 1, 0, 0],
        '╷' => [0, 0, 0, 1],
        '╸' => [2, 0, 0, 0],
        '╹' => [0, 0, 2, 0],
        '╺' => [0, 2, 0, 0],
        '╻' => [0, 0, 0, 2],
        '╼' => [1, 2, 0, 0],
        '╽' => [0, 0, 1, 2],
        '╾' => [2, 1, 0, 0],
        '╿' => [0, 0, 2, 1],

        _ => return None,
    })
}

/// The rectangles of each character for one cell size. Borders repeat a few
/// characters all over the screen.
#[derive(Default)]
pub struct Cache {
    size: [f32; 4],
    shapes: Vec<Option<Shape>>,
}

#[derive(Clone, Copy, Default)]
pub struct Shape {
    len: usize,
    rects: [[f32; 4]; 8],
}

impl Shape {
    pub fn rects(&self) -> &[[f32; 4]] { &self.rects[..self.len] }
}

impl Cache {
    /// Empty if the character has no straight strokes that fit into the cell
    pub fn get(&mut self, ch: char, w: f32, h: f32, cell_width: f32, light: f32) -> Shape {
        let size = [w, h, cell_width, light];
        if self.size != size {
            self.size = size;
            self.shapes.clear();
            self.shapes.resize(128, None);
        }
        let Some(slot) = (ch as usize).checked_sub(0x2500).and_then(|slot| self.shapes.get_mut(slot)) else {
            return Shape::default();
        };
        *slot.get_or_insert_with(|| {
            let mut shape = Shape::default();
            draw(ch, w, h, cell_width, light, |x, y, w, h| {
                shape.rects[shape.len] = [x, y, w, h];
                shape.len += 1;
            });
            shape
        })
    }
}

fn draw(
    ch: char,
    w: f32,
    h: f32,
    cell_width: f32,
    light: f32,
    mut rect: impl FnMut(f32, f32, f32, f32),
) -> bool {
    let Some([left, right, up, down]) = arms(ch) else {
        return false;
    };
    // OSC 66 can widen one glyph. Match the rail spacing of its neighbors.
    let span = if cell_width >= 10. { 4. } else { 3. };
    if w.min(h) < span {
        return false;
    }
    // Transpose the same join rules for vertical strokes.
    axis([left, right, up, down], w, h, light, span, &mut rect);
    axis([up, down, left, right], h, w, light, span, |x, y, w, h| {
        rect(y, x, h, w)
    });
    true
}

fn axis(
    [left, right, up, down]: [u8; 4],
    w: f32,
    h: f32,
    light: f32,
    span: f32,
    mut rect: impl FnMut(f32, f32, f32, f32),
) {
    if left == 0 && right == 0 {
        return;
    }
    let width = |style| match style {
        0 => 0.,
        1 => light,
        2 => light + 1.,
        _ => span,
    };
    let cross = width(up.max(down));
    let near = ((w - cross) / 2.).round();
    let far = near + cross;
    if left == DOUBLE || right == DOUBLE {
        // At a double corner the inner rail stops at the near edge.
        // The outer rail runs across the gap to meet the far edge.
        let top = ((h - span) / 2.).round();
        for (y, branch) in [(top, up), (top + span - 1., down)] {
            if left == right && branch != DOUBLE {
                rect(0., y, w, 1.);
            } else {
                if left != 0 {
                    rect(0., y, if branch == DOUBLE { near + 1. } else { far }, 1.);
                }
                if right != 0 {
                    let x = if branch == DOUBLE { far - 1. } else { near };
                    rect(x, y, w - x, 1.);
                }
            }
        }
        return;
    }
    let mid = |thickness: f32| ((h - thickness) / 2.).round();
    // Stop at the nearest rail of a through double line. At a corner
    // the single arm must meet both rails.
    let through = up == DOUBLE && down == DOUBLE;
    if left == right && !through {
        let t = width(left);
        rect(0., mid(t), w, t);
        return;
    }
    if left > 0 {
        let t = width(left);
        rect(0., mid(t), if through { near + 1. } else { far }, t);
    }
    if right > 0 {
        let t = width(right);
        let x = if through { far - 1. } else { near };
        rect(x, mid(t), w - x, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_shapes_match_their_drawing_at_every_size() {
        let mut cache = Cache::default();
        for (w, h, cell, light) in [(8., 16., 8., 1.), (10., 21., 10., 2.), (20., 21., 10., 2.), (2., 4., 2., 1.), (8., 16., 8., 1.)] {
            for ch in '\u{24ff}'..='\u{2581}' {
                let mut direct = Vec::new();
                let drawn = draw(ch, w, h, cell, light, |x, y, w, h| direct.push([x, y, w, h]));
                for _ in 0..2 { assert_eq!(cache.get(ch, w, h, cell, light).rects(), direct, "{ch}"); }
                assert_eq!(drawn, !direct.is_empty(), "{ch}");
            }
        }
    }

    fn pixels(ch: char, w: usize, h: usize, t: usize) -> Vec<bool> {
        sized_pixels(ch, w, h, w, t)
    }

    fn sized_pixels(ch: char, w: usize, h: usize, cell: usize, t: usize) -> Vec<bool> {
        let mut grid = vec![false; w * h];
        assert!(draw(
            ch,
            w as f32,
            h as f32,
            cell as f32,
            t as f32,
            |x, y, dx, dy| {
                assert!(x >= 0. && y >= 0. && dx > 0. && dy > 0.);
                assert!(x + dx <= w as f32 && y + dy <= h as f32);
                for j in y as usize..(y + dy) as usize {
                    for i in x as usize..(x + dx) as usize {
                        grid[j * w + i] = true;
                    }
                }
            }
        ));
        grid
    }

    #[test]
    fn wide_lines_match_their_single_cell_neighbors() {
        for (w, h) in [(7, 16), (10, 20)] {
            for ch in ['─', '━', '═'] {
                let reference = pixels(ch, w, h, 1);
                let wide = sized_pixels(ch, 2 * w, h, w, 1);
                for (row, single) in wide.chunks_exact(2 * w).zip(reference.chunks_exact(w)) {
                    assert_eq!(row, single.repeat(2), "{ch} at {w}x{h}");
                }
            }
        }
    }

    #[test]
    fn straight_arms_have_the_same_profile_on_opposite_edges() {
        for (w, h, t) in [
            (5, 11, 1),
            (7, 16, 1),
            (10, 20, 1),
            (12, 25, 2),
            (19, 39, 2),
        ] {
            let horizontal = ['─', '━', '═'].map(|c| pixels(c, w, h, t));
            let vertical = ['│', '┃', '║'].map(|c| pixels(c, w, h, t));
            for ch in '─'..='╿' {
                assert_eq!(arms(ch).is_some(), crate::font::lcd_atlas::is_box_glyph(ch));
                let Some([l, r, u, d]) = arms(ch) else {
                    continue;
                };
                let p = pixels(ch, w, h, t);
                for (side, x) in [(l, 0), (r, w - 1)] {
                    for y in 0..h {
                        let i = y * w + x;
                        assert_eq!(
                            p[i],
                            side != 0 && horizontal[side as usize - 1][i],
                            "{ch} at {x},{y}"
                        );
                    }
                }
                for (side, y) in [(u, 0), (d, h - 1)] {
                    for x in 0..w {
                        let i = y * w + x;
                        assert_eq!(
                            p[i],
                            side != 0 && vertical[side as usize - 1][i],
                            "{ch} at {x},{y}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn mixed_corners_join_both_rails_and_double_crossings_keep_the_gap() {
        for (w, h, t) in [(5, 11, 1), (7, 16, 1), (10, 20, 1), (12, 25, 2)] {
            for ch in "╒╓╕╖╘╙╛╜".chars() {
                let mut p = pixels(ch, w, h, t);
                let mut queue = vec![p.iter().position(|v| *v).unwrap()];
                while let Some(i) = queue.pop() {
                    if !p[i] {
                        continue;
                    }
                    p[i] = false;
                    if i % w > 0 {
                        queue.push(i - 1);
                    }
                    if i % w + 1 < w {
                        queue.push(i + 1);
                    }
                    if i >= w {
                        queue.push(i - w);
                    }
                    if i + w < w * h {
                        queue.push(i + w);
                    }
                }
                assert!(!p.contains(&true), "{ch} at {w}x{h}");
            }
            for ch in "╬╪╫".chars() {
                assert!(!pixels(ch, w, h, t)[h / 2 * w + w / 2], "{ch} at {w}x{h}");
            }
        }
    }
}
