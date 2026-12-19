//! Layout calculation: convert split tree into pixel rectangles
//!
//! Recursively walks the binary tree, dividing the available rectangle
//! according to split direction and ratio.

#[cfg(test)]
use std::collections::HashMap;

use super::split_tree::{Node, NodeId, SplitTree};
use super::{Direction, NavDirection, PaneId, PaneRect};

/// Padding on each side of the divider line (between text and line)
pub const BORDER_PADDING: f32 = 4.0;

/// Width of the divider line itself
pub const DIVIDER_LINE_WIDTH: f32 = 1.0;

/// Total gap between panes (padding + line + padding)
pub const BORDER_WIDTH: f32 = BORDER_PADDING * 2.0 + DIVIDER_LINE_WIDTH;

/// A divider line between two panes
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Divider {
    node: NodeId,
    pub direction: Direction,
    area: PaneRect,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The initial click can be anywhere in the gap. Move the guide by the
/// displacement from that click so grabbing the padding never causes a jump.
pub struct DividerDrag {
    pub divider: Divider,
    pub center_on_click: bool,
    start: f32,
    original: f32,
    span: f32,
    limits: (f32, f32),
    position: f32,
}

impl DividerDrag {
    pub fn motion(&mut self, x: f32, y: f32) -> bool {
        let at = if self.divider.direction == Direction::Horizontal { x } else { y };
        // A small wobble during a click should not shift a cell boundary.
        if self.position == self.original && (at - self.start).abs() < 3. { return false; }
        self.center_on_click = false;
        let next = (self.original + (at - self.start).round()).clamp(self.limits.0, self.limits.1);
        let changed = self.position != next;
        self.position = next;
        changed
    }

    pub fn guide(&self) -> PaneRect {
        let d = self.divider;
        let delta = self.position - self.original;
        match d.direction {
            Direction::Horizontal => PaneRect::new(d.x + delta - 1., d.y, 3., d.height),
            Direction::Vertical => PaneRect::new(d.x, d.y + delta - 1., d.width, 3.),
        }
    }

    pub(super) fn apply(&self, tree: &mut SplitTree) -> bool {
        if self.center_on_click { return tree.set_ratio(self.divider.node, 0.5); }
        self.position != self.original && tree.set_ratio(self.divider.node, self.position / self.span)
    }

    pub fn valid(&self, layout: &Layout) -> bool {
        layout.dividers.contains(&self.divider)
    }
}

// Work back from the leaves, accounting for the fixed ratios of nested
// splits. Round up to keep at least one full cell even after pixel rounding.
fn minimum_span(tree: &SplitTree, node: NodeId, axis: Direction, cell: f32) -> f32 {
    let Some(Node::Split { direction, ratio, first, second }) = tree.get(node) else {
        return cell.ceil();
    };
    let a = minimum_span(tree, *first, axis, cell);
    let b = minimum_span(tree, *second, axis, cell);
    if *direction == axis {
        (a / ratio).max(b / (1. - ratio)).ceil() + BORDER_WIDTH
    } else {
        a.max(b)
    }
}

/// Tree order is stable across redraws. Retain both tiles and borders so
/// input and rendering never have to reconstruct the split geometry.
#[derive(Default)]
pub struct Layout {
    pub tiles: Vec<(PaneId, PaneRect)>,
    pub dividers: Vec<Divider>,
}

impl Layout {
    pub fn tile(&self, id: PaneId) -> Option<PaneRect> {
        self.tiles.iter().find(|(pid, _)| *pid == id).map(|(_, rect)| *rect)
    }

    pub fn divider_at(&self, x: f32, y: f32) -> Option<&Divider> {
        self.dividers.iter().find(|d| {
            let offset = match d.direction {
                Direction::Horizontal => x - d.x,
                Direction::Vertical => y - d.y,
            };
            d.area.contains(x, y) && (-BORDER_PADDING..DIVIDER_LINE_WIDTH + BORDER_PADDING).contains(&offset)
        })
    }

    pub(super) fn grab(&self, tree: &SplitTree, x: f32, y: f32, cell_w: f32, cell_h: f32) -> Option<DividerDrag> {
        let d = *self.divider_at(x, y)?;
        let (start, line, origin, extent, cell) = match d.direction {
            Direction::Horizontal => (x, d.x, d.area.x, d.area.width, cell_w),
            Direction::Vertical => (y, d.y, d.area.y, d.area.height, cell_h),
        };
        let Some(Node::Split { first, second, .. }) = tree.get(d.node) else { return None };
        let span = extent - BORDER_WIDTH;
        if span <= 0. { return None; }
        let original = line - origin - BORDER_PADDING;
        let lo = minimum_span(tree, *first, d.direction, cell).max((span * 0.1).round());
        let hi = (span - minimum_span(tree, *second, d.direction, cell)).min((span * 0.9).round());
        Some(DividerDrag {
            divider: d, center_on_click: false, start, original, span, position: original,
            limits: (lo.min(original), hi.max(original)),
        })
    }

    /// Navigate from `current_pane` in `direction`.
    /// Uses layout rects to find the nearest pane in the given direction.
    pub fn navigate(
        &self,
        current_pane: PaneId,
        direction: NavDirection,
        rank: impl Fn(PaneId) -> u64,
    ) -> Option<PaneId> {
        // Compare facing edges, not centers. A full-height pane has no
        // up/down neighbor even when a pane to its side is split in two.
        let axes = |r: &PaneRect| match direction {
            NavDirection::Left | NavDirection::Right => (r.x, r.width, r.y, r.height),
            NavDirection::Up | NavDirection::Down => (r.y, r.height, r.x, r.width),
        };
        let (start, size, cross, span) = axes(&self.tile(current_pane)?);
        let mut best = None;
        for &(pid, rect) in &self.tiles {
            let (pos, length, offset, width) = axes(&rect);
            let gap = match direction {
                NavDirection::Left | NavDirection::Up => start - (pos + length),
                NavDirection::Right | NavDirection::Down => pos - (start + size),
            };
            let shared = (cross + span).min(offset + width) - cross.max(offset);
            if gap < 0.0 || shared <= 0.0 || length <= 0.0 {
                continue;
            }
            // Prefer the nearest divider, then the longest shared edge.
            // Even halves can differ by one pixel after layout rounding.
            // Treat them as equal so a return trip recalls the last pane.
            let half = (span - BORDER_WIDTH) * 0.5;
            let edge = if (shared - half).abs() <= 0.5 { half } else { shared };
            let distance = (cross + span * 0.5 - (offset + width * 0.5)).abs();
            let score = (gap, -edge, std::cmp::Reverse(rank(pid)), distance);
            if best.is_none_or(|(_, best)| score < best) {
                best = Some((pid, score));
            }
        }

        best.map(|(pid, _)| pid)
    }

    pub fn update(&mut self, tree: &SplitTree, available: PaneRect) {
        self.tiles.clear();
        self.dividers.clear();
        if let Some(root) = tree.root {
            arrange(tree, root, available, self);
        }
    }
}

#[cfg(test)]
pub fn calculate_layout(tree: &SplitTree, available: PaneRect) -> HashMap<PaneId, PaneRect> {
    let mut layout = Layout::default();
    layout.update(tree, available);
    layout.tiles.into_iter().collect()
}

#[cfg(test)]
fn calculate_dividers(tree: &SplitTree, available: PaneRect) -> Vec<Divider> {
    let mut layout = Layout::default();
    layout.update(tree, available);
    layout.dividers
}

fn arrange(tree: &SplitTree, node_id: NodeId, rect: PaneRect, out: &mut Layout) {
    match tree.get(node_id) {
        Some(Node::Leaf { pane_id }) => out.tiles.push((*pane_id, rect)),
        Some(Node::Split {
            direction,
            ratio,
            first,
            second,
        }) => {
            let dir = *direction;
            let r = *ratio;
            let f = *first;
            let s = *second;
            let (first_rect, second_rect) = split_rect(rect, dir, r);

            // Divider line at the center of the gap between panes
            match dir {
                Direction::Horizontal => {
                    let line_x = first_rect.x + first_rect.width + BORDER_PADDING;
                    out.dividers.push(Divider {
                        node: node_id, direction: dir, area: rect,
                        x: line_x,
                        y: rect.y,
                        width: DIVIDER_LINE_WIDTH,
                        height: rect.height,
                    });
                }
                Direction::Vertical => {
                    let line_y = first_rect.y + first_rect.height + BORDER_PADDING;
                    out.dividers.push(Divider {
                        node: node_id, direction: dir, area: rect,
                        x: rect.x,
                        y: line_y,
                        width: rect.width,
                        height: DIVIDER_LINE_WIDTH,
                    });
                }
            }

            arrange(tree, f, first_rect, out);
            arrange(tree, s, second_rect, out);
        }
        None => {}
    }
}

/// Split a rectangle into two parts based on direction and ratio
pub(super) fn split_rect(rect: PaneRect, direction: Direction, ratio: f32) -> (PaneRect, PaneRect) {
    match direction {
        Direction::Horizontal => {
            let total = (rect.width - BORDER_WIDTH).max(0.0);
            let first_w = (total * ratio).round();
            let second_w = total - first_w;
            (
                PaneRect::new(rect.x, rect.y, first_w, rect.height),
                PaneRect::new(
                    rect.x + first_w + BORDER_WIDTH,
                    rect.y,
                    second_w,
                    rect.height,
                ),
            )
        }
        Direction::Vertical => {
            let total = (rect.height - BORDER_WIDTH).max(0.0);
            let first_h = (total * ratio).round();
            let second_h = total - first_h;
            (
                PaneRect::new(rect.x, rect.y, rect.width, first_h),
                PaneRect::new(
                    rect.x,
                    rect.y + first_h + BORDER_WIDTH,
                    rect.width,
                    second_h,
                ),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::split_tree::SplitTree;

    #[test]
    fn navigate_prefers_the_pane_beside_over_a_closer_center_above() {
        let tree = {
            let mut tree = SplitTree::new(PaneId(0));
            tree.split(PaneId(0), PaneId(1), Direction::Vertical, 0.5);
            tree.split(PaneId(1), PaneId(2), Direction::Horizontal, 0.3);
            tree
        };
        let mut layout = Layout::default();
        layout.update(&tree, PaneRect::new(0., 0., 1920., 1080.));
        assert_eq!(layout.navigate(PaneId(2), NavDirection::Left, |_| 0), Some(PaneId(1)));
        assert_eq!(layout.navigate(PaneId(1), NavDirection::Right, |_| 0), Some(PaneId(2)));
        assert_eq!(layout.navigate(PaneId(2), NavDirection::Up, |_| 0), Some(PaneId(0)));
        assert_eq!(layout.navigate(PaneId(0), NavDirection::Down, |_| 0), Some(PaneId(2)));
        assert_eq!(layout.navigate(PaneId(1), NavDirection::Left, |_| 0), None);
    }

    #[test]
    fn navigation_favors_shared_edge_over_center_distance() {
        let mut tree = SplitTree::new(PaneId(0));
        tree.split(PaneId(0), PaneId(1), Direction::Horizontal, 0.5);
        tree.split(PaneId(1), PaneId(2), Direction::Vertical, 0.45);
        tree.split(PaneId(2), PaneId(3), Direction::Vertical, 0.5);
        let mut layout = Layout::default();
        layout.update(&tree, PaneRect::new(0., 0., 1000., 600.));
        assert_eq!(layout.navigate(PaneId(0), NavDirection::Right, |_| 0), Some(PaneId(1)));
        assert_eq!(layout.navigate(PaneId(1), NavDirection::Down, |_| 0), Some(PaneId(2)));
    }

    #[test]
    fn test_navigate() {
        let tree = {
            let mut t = SplitTree::new(PaneId(0));
            t.split(PaneId(0), PaneId(1), Direction::Horizontal, 0.5);
            t
        };
        let mut layout = Layout::default();
        layout.update(&tree, PaneRect::new(0., 0., 809., 600.));
        assert_eq!(
            layout.navigate(PaneId(0), NavDirection::Right, |_| 0),
            Some(PaneId(1))
        );
        assert_eq!(
            layout.navigate(PaneId(1), NavDirection::Left, |_| 0),
            Some(PaneId(0))
        );
        assert_eq!(layout.navigate(PaneId(0), NavDirection::Left, |_| 0), None);
    }

    #[test]
    fn test_single_pane_layout() {
        let tree = SplitTree::new(PaneId(0));
        let available = PaneRect::new(0.0, 0.0, 800.0, 600.0);
        let layout = calculate_layout(&tree, available);

        assert_eq!(layout.len(), 1);
        let r = layout.get(&PaneId(0)).unwrap();
        assert_eq!(r.x, 0.0);
        assert_eq!(r.y, 0.0);
        assert_eq!(r.width, 800.0);
        assert_eq!(r.height, 600.0);
    }

    #[test]
    fn split_narrower_than_divider_has_no_negative_size() {
        let mut tree = SplitTree::new(PaneId(0));
        tree.split(PaneId(0), PaneId(1), Direction::Horizontal, 0.5);
        tree.split(PaneId(1), PaneId(2), Direction::Vertical, 0.5);
        let layout = calculate_layout(&tree, PaneRect::new(0.0, 0.0, 6.0, 4.0));
        assert!(layout.values().all(|r| r.width >= 0.0 && r.height >= 0.0));
    }

    #[test]
    fn test_horizontal_split_layout() {
        let mut tree = SplitTree::new(PaneId(0));
        tree.split(PaneId(0), PaneId(1), Direction::Horizontal, 0.5);

        // Total = 809 - 9 (BORDER_WIDTH) = 800, half = 400
        let available = PaneRect::new(0.0, 0.0, 809.0, 600.0);
        let layout = calculate_layout(&tree, available);

        assert_eq!(layout.len(), 2);
        let left = layout.get(&PaneId(0)).unwrap();
        let right = layout.get(&PaneId(1)).unwrap();

        assert_eq!(left.width, 400.0);
        assert_eq!(right.width, 400.0);
        assert_eq!(left.x, 0.0);
        assert_eq!(right.x, 409.0); // 400 + 9 (BORDER_WIDTH)
    }

    #[test]
    fn test_vertical_split_layout() {
        let mut tree = SplitTree::new(PaneId(0));
        tree.split(PaneId(0), PaneId(1), Direction::Vertical, 0.5);

        // Total = 609 - 9 = 600, half = 300
        let available = PaneRect::new(0.0, 0.0, 800.0, 609.0);
        let layout = calculate_layout(&tree, available);

        let top = layout.get(&PaneId(0)).unwrap();
        let bottom = layout.get(&PaneId(1)).unwrap();

        assert_eq!(top.height, 300.0);
        assert_eq!(bottom.height, 300.0);
        assert_eq!(top.y, 0.0);
        assert_eq!(bottom.y, 309.0);
    }

    #[test]
    fn test_nested_layout() {
        let mut tree = SplitTree::new(PaneId(0));
        tree.split(PaneId(0), PaneId(1), Direction::Horizontal, 0.5);
        tree.split(PaneId(1), PaneId(2), Direction::Vertical, 0.5);

        let available = PaneRect::new(0.0, 0.0, 809.0, 609.0);
        let layout = calculate_layout(&tree, available);

        assert_eq!(layout.len(), 3);
        let left = layout.get(&PaneId(0)).unwrap();
        let top_right = layout.get(&PaneId(1)).unwrap();
        let bottom_right = layout.get(&PaneId(2)).unwrap();

        // Left pane: full height, half width
        assert_eq!(left.width, 400.0);
        assert_eq!(left.height, 609.0);

        // Top-right: half of right area
        assert_eq!(top_right.x, 409.0);
        assert!(top_right.height > 0.0);

        // Bottom-right: below top-right
        assert_eq!(bottom_right.x, 409.0);
        assert!(bottom_right.y > top_right.y);
    }

    #[test]
    fn test_dividers_single_pane() {
        let tree = SplitTree::new(PaneId(0));
        let available = PaneRect::new(0.0, 0.0, 800.0, 600.0);
        let dividers = calculate_dividers(&tree, available);
        assert!(dividers.is_empty());
    }

    #[test]
    fn test_dividers_horizontal_split() {
        let mut tree = SplitTree::new(PaneId(0));
        tree.split(PaneId(0), PaneId(1), Direction::Horizontal, 0.5);

        let available = PaneRect::new(0.0, 0.0, 809.0, 600.0);
        let dividers = calculate_dividers(&tree, available);

        assert_eq!(dividers.len(), 1);
        let div = &dividers[0];
        // Divider at center of gap: left_width(400) + padding(4) = 404
        assert_eq!(div.x, 404.0);
        assert_eq!(div.y, 0.0);
        assert_eq!(div.width, DIVIDER_LINE_WIDTH);
        assert_eq!(div.height, 600.0);
    }

    #[test]
    fn test_dividers_nested() {
        let mut tree = SplitTree::new(PaneId(0));
        tree.split(PaneId(0), PaneId(1), Direction::Horizontal, 0.5);
        tree.split(PaneId(1), PaneId(2), Direction::Vertical, 0.5);

        let available = PaneRect::new(0.0, 0.0, 809.0, 609.0);
        let dividers = calculate_dividers(&tree, available);

        // 2 dividers: vertical (between left and right) + horizontal (between top-right and bottom-right)
        assert_eq!(dividers.len(), 2);
    }
}
