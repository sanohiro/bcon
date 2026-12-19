//! Ownership of in-progress pointer interactions on the foreground VT.
use super::MouseButton;
use crate::{
    constants::DOUBLE_CLICK_THRESHOLD_MS,
    pane::PaneId,
    terminal::{Terminal, WheelRemainder},
};

/// During a two-finger scroll, scroll_offset names the partially visible
/// top row. The clipped fraction is presentation state, never PTY motion.
pub struct HistorySlide {
    pub pane: PaneId,
    pub stream: u64,
    pub clipped: f64,
}

impl HistorySlide {
    pub fn position(offset: usize, clipped: f64, lines: f64, limit: usize) -> (usize, f64) {
        let position = (offset as f64 - clipped - lines).clamp(0.0, limit as f64);
        // Suppress floating-point residue at a whole row, including live view.
        let position = if (position - position.round()).abs() < 1e-9 {
            position.round()
        } else {
            position
        };
        let top = position.ceil();
        (top as usize, top - position)
    }

    pub fn finish(self, tabs: &mut crate::pane::tab::TabManager) {
        if let Some(pane) = tabs.tabs.iter_mut().find_map(|tab| tab.panes.get_mut(&self.pane)) {
            let term = &mut pane.terminal;
            if self.clipped >= 0.5 {
                term.scroll_forward(1);
            }
            term.mark_all_dirty();
        }
    }
}

#[test]
fn history_slide_clips_without_losing_subpixel_motion() {
    let (mut top, mut clip) = (0, 0.0);
    for _ in 0..5 {
        (top, clip) = HistorySlide::position(top, clip, -0.25, 3);
    }
    assert_eq!((top, clip), (2, 0.75));
    assert_eq!(HistorySlide::position(top, clip, 0.5, 3), (1, 0.25));
    assert_eq!(HistorySlide::position(top, clip, 2.0, 3), (0, 0.0));
    assert_eq!(HistorySlide::position(top, clip, -2.0, 3), (3, 0.0));
    assert_eq!(HistorySlide::position(0, 0.0, -1.0, 0), (0, 0.0));
}

#[derive(Default)]
pub struct PointerState {
    pub selecting: bool,
    pub forced_local: u8,
    pub held: Vec<MouseButton>,
    // Last coordinates in the owning pane, before any relayout or focus change.
    pub position: (usize, usize, Option<(u32, u32)>),
    pub clicks: Clicks,
    wheel_target: Option<(Option<PaneId>, u64)>,
    wheel: WheelRemainder,
}

impl PointerState {
    /// End only presses sent to the application. Interrupted local selections
    /// must not trigger a copy like a real left-button release would.
    pub fn cancel(&mut self, owner: &Terminal) {
        let (col, row, pixels) = self.position;
        for button in self.held.drain(..) {
            let _ = owner.send_mouse_release(button as u8, col, row, pixels);
        }
        self.selecting = false;
        self.forced_local = 0;
        self.clicks = Clicks::default();
        self.wheel_target = None;
    }

    /// None is the notification panel, which scrolls in whole entries.
    pub fn wheel(&mut self, pane: Option<PaneId>, stream: u64) -> &mut WheelRemainder {
        if self.wheel_target != Some((pane, stream)) {
            self.wheel_target = Some((pane, stream));
            self.wheel = WheelRemainder::default();
        }
        &mut self.wheel
    }
}

#[derive(Default)]
pub struct Clicks {
    last: Option<(u64, usize, usize)>,
    time: u64,
    count: u8,
}

impl Clicks {
    pub fn press(&mut self, stream: u64, time: u64, col: usize, row: usize) -> u8 {
        let key = (stream, col, row);
        let close = time
            .checked_sub(self.time)
            .is_some_and(|dt| u128::from(dt) < DOUBLE_CLICK_THRESHOLD_MS * 1000);
        self.count = if self.last == Some(key) && close {
            (self.count + 1).min(3)
        } else {
            1
        };
        self.last = Some(key);
        self.time = time;
        self.count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_scroll_ends_per_axis_and_cannot_cross_devices_or_panes() {
        use super::super::ScrollAxis::{Horizontal, Vertical};
        let mut pointer = PointerState::default();
        let wheel = pointer.wheel(Some(PaneId(1)), 1);
        assert_eq!(wheel.steps(Vertical, 0.75, true), 0);
        assert_eq!(wheel.steps(Horizontal, 0.75, true), 0);
        assert_eq!(wheel.steps(Vertical, 0.0, true), 0);
        assert_eq!(wheel.steps(Horizontal, 0.25, true), 1);
        assert_eq!(wheel.steps(Vertical, 0.75, true), 0);
        assert_eq!(pointer.wheel(Some(PaneId(1)), 2).steps(Vertical, 0.75, true), 0);
        assert_eq!(pointer.wheel(Some(PaneId(2)), 2).steps(Vertical, 0.75, true), 0);
        assert_eq!(pointer.wheel(Some(PaneId(2)), 2).steps(Vertical, 0.25, true), 1);
        assert_eq!(pointer.wheel(None, 2).steps(Vertical, 0.75, true), 0);
        assert_eq!(pointer.wheel(Some(PaneId(2)), 2).steps(Vertical, 0.25, true), 0);
    }

    #[test]
    fn clicks_require_one_source_cell_and_physical_time_window() {
        let mut clicks = Clicks::default();
        assert_eq!(clicks.press(1, 10, 0, 0), 1);
        assert_eq!(clicks.press(1, 30, 0, 0), 2);
        assert_eq!(clicks.press(1, 40, 0, 0), 3);
        assert_eq!(clicks.press(2, 50, 0, 0), 1);
        assert_eq!(clicks.press(2, 60, 1, 0), 1);
        assert_eq!(clicks.press(2, 400_000, 1, 0), 1);
        assert_eq!(clicks.press(2, 0, 1, 0), 1);
    }
}
