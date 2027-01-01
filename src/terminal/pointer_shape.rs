//! OSC 22 names and cursor artwork shared by KMS and the software overlay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerShape {
    #[default]
    Crosshair,
    Text,
    Pointer,
    Wait,
    Arrow,
    EwResize,
    NsResize,
}

impl PointerShape {
    pub const ALL: [Self; 7] = [
        Self::Crosshair, Self::Text, Self::Pointer, Self::Wait, Self::Arrow, Self::EwResize, Self::NsResize,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Crosshair => "crosshair",
            Self::Text => "text",
            Self::Pointer => "pointer",
            Self::Wait => "wait",
            Self::Arrow => "default",
            Self::EwResize => "ew-resize",
            Self::NsResize => "ns-resize",
        }
    }

    pub fn parse(name: &[u8]) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name().as_bytes() == name)
    }

    /// Bounds of the software overlay, including its outline and hotspot.
    pub fn bounds(self, x: i32, y: i32, scale: i32) -> [i32; 4] {
        let (mut left, mut top, mut right, mut bottom) = (0, 0, 0, 0);
        self.draw(scale, |dx, dy, w, h, _| {
            left = left.min(dx);
            top = top.min(dy);
            right = right.max(dx + w);
            bottom = bottom.max(dy + h);
        });
        [x + left, y + top, right - left, bottom - top]
    }

    /// White rectangles relative to the hotspot, painted over a black outline.
    pub fn draw(self, scale: i32, mut rect: impl FnMut(i32, i32, i32, i32, bool)) {
        let parts: &[(i32, i32, i32, i32)] = match self {
            Self::EwResize | Self::NsResize => &[
                (-7, 0, 15, 1), (-6, -1, 1, 3), (6, -1, 1, 3),
                (-5, -2, 1, 5), (5, -2, 1, 5), (-4, -3, 1, 7), (4, -3, 1, 7),
            ],
            Self::Crosshair => &[(-5, -1, 11, 3), (-1, -5, 3, 11)],
            Self::Text => &[(-3, -6, 7, 1), (0, -5, 1, 11), (-3, 6, 7, 1)],
            Self::Pointer => &[
                (0, 0, 2, 11), (3, 5, 2, 6), (6, 6, 2, 5), (9, 7, 2, 4),
                (-4, 8, 2, 2), (-3, 10, 3, 2), (-1, 11, 12, 2), (1, 13, 9, 3),
            ],
            Self::Wait => &[
                (-4, -6, 9, 2), (-3, -4, 7, 2), (-2, -2, 5, 1), (-1, -1, 3, 3),
                (-2, 2, 5, 1), (-3, 3, 7, 2), (-4, 5, 9, 2),
            ],
            Self::Arrow => &[
                (0, 0, 1, 13), (1, 1, 1, 11), (2, 2, 1, 9), (3, 3, 1, 7),
                (4, 4, 1, 7), (5, 5, 1, 8), (6, 6, 1, 9), (7, 7, 1, 3),
                (8, 8, 1, 2), (9, 9, 1, 1), (7, 12, 1, 3),
            ],
        };
        for outline in [1, 0] {
            for &(x, y, w, h) in parts {
                let (x, y, w, h) = if self == Self::NsResize { (y, x, h, w) } else { (x, y, w, h) };
                // Keep the hotspot inside the same source pixel at every scale.
                let offset = (scale - 1) / 2;
                rect((x - outline) * scale - offset, (y - outline) * scale - offset,
                     (w + 2 * outline) * scale, (h + 2 * outline) * scale, outline == 0);
            }
        }
    }
}

#[test]
fn resize_cursor_names_and_bounds() {
    use PointerShape::{EwResize, NsResize};
    for shape in [EwResize, NsResize] {
        assert_eq!(PointerShape::parse(shape.name().as_bytes()), Some(shape));
    }
    assert_eq!(EwResize.bounds(0, 0, 1), [-8, -4, 17, 9]);
    assert_eq!(NsResize.bounds(0, 0, 1), [-4, -8, 9, 17]);
}

#[test]
fn pointer_damage_tracks_scaled_artwork() {
    assert_eq!(PointerShape::Arrow.bounds(0, 0, 1), [-1, -1, 12, 17]);
    assert_eq!(PointerShape::Arrow.bounds(5, 6, 2), [3, 4, 24, 34]);
    assert_eq!(PointerShape::Text.bounds(0, 0, 3), [-13, -22, 27, 45]);
}
