//! Ownership of in-progress pointer interactions on the foreground VT.
use super::{MouseButton, ScrollAxis};
use std::time::{Duration, Instant};
use crate::terminal::CopyModeState;
use crate::{
    constants::DOUBLE_CLICK_THRESHOLD_MS,
    pane::PaneId,
    terminal::{Terminal, WheelRemainder},
};

/// Effective XKB state in dispatch order, including remapped modifiers.
#[derive(Clone, Copy, Default)]
pub struct MouseModifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl MouseModifiers {
    /// xterm Cb bits shared by button, motion and wheel reports.
    pub fn bits(self) -> u8 {
        (self.shift as u8) << 2 | (self.alt as u8) << 3 | (self.ctrl as u8) << 4
    }
}

/// During a two-finger scroll, scroll_offset names the partially visible
/// top row. The clipped fraction is presentation state, never PTY motion.
pub struct HistorySlide {
    pub pane: PaneId,
    pub stream: u64,
    pub pointer: (f64, f64),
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

    /// Scroll by a fraction of rows. Returns whether the picture changes,
    /// and whether the view was already as far as it goes.
    pub fn scroll(
        slide: &mut Option<Self>, term: &mut Terminal,
        pane: PaneId, stream: u64, pointer: (f64, f64), lines: f64, cell_h: f64,
    ) -> (bool, bool) {
        let clipped = slide.as_ref().map_or(0.0, |s| s.clipped);
        let old = (term.scroll_offset, clipped);
        let (top, next) = Self::position(old.0, clipped, lines, term.grid.scrollback_len());
        let changed = top != old.0 || (clipped * cell_h).round() != (next * cell_h).round();
        if changed { term.move_view(top); }
        *slide = (next > 0.0).then_some(Self { pane, stream, pointer, clipped: next });
        (changed, lines != 0.0 && (top, next) == old)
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

/// A local drag keeps its anchor in history while the endpoint stays on screen.
pub struct Drag {
    pub selection: CopyModeState,
    alternate: bool,
    size: (usize, usize),
    edge: i8,
    next: Option<Instant>,
}

impl Drag {
    pub fn new(term: &Terminal, row: usize, col: usize, block: bool) -> Self {
        let mut selection = CopyModeState::new(row, col);
        selection.toggle_selection(term.grid.scrollback_total().saturating_sub(term.scroll_offset as u64), block);
        Self {
            selection, alternate: term.grid.is_alternate_screen(),
            size: (term.grid.rows(), term.grid.cols()), edge: 0, next: None,
        }
    }

    pub fn valid(&self, term: &Terminal) -> bool {
        term.selection.is_some() && self.alternate == term.grid.is_alternate_screen()
            && self.size == (term.grid.rows(), term.grid.cols())
            && term.search.is_none() && term.copy_mode.is_none()
    }

    pub fn motion(&mut self, row: usize, col: usize, inside: bool, now: Instant) {
        self.selection.cursor_row = row;
        self.selection.cursor_col = col;
        let edge = if self.alternate || !inside || self.size.0 < 2 { 0 }
            else if row == 0 { -1 } else if row + 1 == self.size.0 { 1 } else { 0 };
        if edge != self.edge {
            self.edge = edge;
            self.next = (edge != 0).then(|| now + Duration::from_millis(180));
        }
    }

    pub fn update(&mut self, term: &mut Terminal, now: Instant) -> bool {
        let before = term.scroll_offset;
        if self.next.is_some_and(|at| now >= at) {
            if self.edge < 0 { term.scroll_back(1); } else { term.scroll_forward(1); }
            self.next = (before != term.scroll_offset).then(|| now + Duration::from_millis(40));
        }
        let old = term.selection;
        term.project_drag(&self.selection);
        old != term.selection || before != term.scroll_offset
    }

    pub fn deadline(&self) -> Option<Instant> { self.next }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WheelTarget {
    Pane(PaneId),
    Notifications,
    UrlMenu,
    TabBar(ScrollAxis),
}

#[derive(Default)]
pub struct PointerState {
    pub drag: Option<Drag>,
    /// The press was a plain click, which a shell prompt may take.
    pub plain_click: bool,
    pub divider: Option<crate::pane::layout::DividerDrag>,
    pub tab: Option<crate::pane::tab_bar::TabDrag>,
    pub forced_local: u8,
    pub held: Vec<MouseButton>,
    // Last coordinates in the owning pane, before any relayout or focus change.
    pub position: (usize, usize, Option<(u32, u32)>),
    pub clicks: Clicks,
    wheel_target: Option<(WheelTarget, u64)>,
    wheel: WheelRemainder,
}

impl PointerState {
    /// Keep routing to the original pane until the last app button is
    /// released or the local selection drag finishes.
    pub fn captured(&self) -> bool {
        !self.held.is_empty() || self.drag.is_some() || self.divider.is_some() || self.tab.is_some()
    }

    /// End only presses sent to the application. Interrupted local selections
    /// must not trigger a copy like a real left-button release would.
    pub fn cancel(&mut self, owner: &Terminal) {
        self.tab = None;
        self.wheel_target = None;
        self.focus_changed(owner);
    }

    pub fn focus_changed(&mut self, owner: &Terminal) {
        let (col, row, pixels) = self.position;
        for button in self.held.drain(..) {
            let _ = owner.send_mouse_release(button as u8, col, row, pixels);
        }
        self.divider = None;
        self.drag = None;
        self.forced_local = 0;
        self.clicks = Clicks::default();
        // The tab strip remains the same scroll target across a tab switch.
        if !matches!(self.wheel_target, Some((WheelTarget::TabBar(_), _))) {
            self.wheel_target = None;
        }
    }

    /// Lock one axis per gesture or wheel burst. Both axes can arrive in
    /// the same report, with vertical dispatched first.
    pub fn tab_steps(&mut self, axis: ScrollAxis, stream: u64, amount: f64) -> i32 {
        if let Some((WheelTarget::TabBar(locked), id)) = self.wheel_target {
            if id == stream && locked != axis { return 0; }
        }
        if amount == 0.0 {
            self.wheel_target = None;
            return 0;
        }
        self.wheel(WheelTarget::TabBar(axis), stream).menu_steps(amount)
    }

    /// Fractional notches belong to one device and one input target.
    pub fn wheel(&mut self, target: WheelTarget, stream: u64) -> &mut WheelRemainder {
        if self.wheel_target != Some((target, stream)) {
            self.wheel_target = Some((target, stream));
            self.wheel = WheelRemainder::default();
        }
        &mut self.wheel
    }
}

/// The first press of a click sequence. Later presses act on its cell.
#[derive(Clone, Copy)]
struct Click {
    stream: u64,
    at: (f64, f64),
    cell: (usize, usize),
}

impl Click {
    fn near(&self, (x, y): (f64, f64), slop: f64) -> bool {
        (x - self.at.0).hypot(y - self.at.1) <= slop
    }
}

#[derive(Default)]
pub struct Clicks {
    first: Option<Click>,
    divider: Option<(u64, crate::pane::layout::Divider)>,
    time: u64,
    count: u8,
}

impl Clicks {
    /// A drag that returns to its start is still a drag.
    pub fn motion(&mut self, at: (f64, f64), slop: f64) {
        self.first.take_if(|first| !first.near(at, slop));
    }

    fn close_in_time(&self, time: u64) -> bool {
        time
            .checked_sub(self.time)
            .is_some_and(|dt| u128::from(dt) < DOUBLE_CLICK_THRESHOLD_MS * 1000)
    }

    pub fn press_divider(&mut self, stream: u64, time: u64, drag: &mut crate::pane::layout::DividerDrag) {
        let key = (stream, drag.divider);
        drag.center_on_click = self.divider == Some(key) && self.close_in_time(time);
        *self = Self { time, divider: (!drag.center_on_click).then_some(key), ..Self::default() };
    }

    /// Count a press and return the cell it acts on. Hands move a little
    /// between clicks, so compare distances and keep the first cell.
    pub fn press(&mut self, stream: u64, time: u64, at: (f64, f64), cell: (usize, usize), slop: f64) -> (u8, (usize, usize)) {
        self.divider = None;
        let first = self.first.filter(|first| {
            self.count < 3 && first.stream == stream && first.near(at, slop) && self.close_in_time(time)
        });
        self.count = if first.is_some() { self.count + 1 } else { 1 };
        self.time = time;
        (self.count, self.first.insert(first.unwrap_or(Click { stream, at, cell })).cell)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_scroll_ends_per_axis_and_cannot_cross_devices_or_panes() {
        use super::super::ScrollAxis::{Horizontal, Vertical};
        let mut pointer = PointerState::default();
        let wheel = pointer.wheel(WheelTarget::Pane(PaneId(1)), 1);
        assert_eq!(wheel.steps(Vertical, 0.75, true), 0);
        assert_eq!(wheel.steps(Horizontal, 0.75, true), 0);
        assert_eq!(wheel.steps(Vertical, 0.0, true), 0);
        assert_eq!(wheel.steps(Horizontal, 0.25, true), 1);
        assert_eq!(wheel.steps(Vertical, 0.75, true), 0);
        assert_eq!(pointer.wheel(WheelTarget::Pane(PaneId(1)), 2).steps(Vertical, 0.75, true), 0);
        assert_eq!(pointer.wheel(WheelTarget::Pane(PaneId(2)), 2).steps(Vertical, 0.75, true), 0);
        assert_eq!(pointer.wheel(WheelTarget::Pane(PaneId(2)), 2).steps(Vertical, 0.25, true), 1);
        assert_eq!(pointer.wheel(WheelTarget::Notifications, 2).steps(Vertical, 0.75, true), 0);
        assert_eq!(pointer.tab_steps(Vertical, 2, 0.75), 0);
        assert_eq!(pointer.wheel(WheelTarget::Pane(PaneId(2)), 2).steps(Vertical, 0.25, true), 0);
    }

    #[test]
    fn tab_scroll_locks_one_axis_until_stop_or_new_burst() {
        use ScrollAxis::{Horizontal, Vertical};
        let mut pointer = PointerState::default();
        assert_eq!(pointer.tab_steps(Vertical, 1, 1.5), 1);
        assert_eq!(pointer.tab_steps(Horizontal, 1, -2.0), 0);
        assert_eq!(pointer.tab_steps(Horizontal, 1, 0.0), 0);
        assert_eq!(pointer.tab_steps(Vertical, 1, 0.5), 1);
        assert_eq!(pointer.tab_steps(Vertical, 1, 0.0), 0);
        assert_eq!(pointer.tab_steps(Horizontal, 1, -1.5), -1);
        assert_eq!(pointer.tab_steps(Vertical, 2, -0.5), 0);
        assert_eq!(pointer.tab_steps(Vertical, 2, 1.0), 1);
    }

    #[test]
    fn clicks_require_one_source_place_and_physical_time_window() {
        let mut clicks = Clicks::default();
        // Cells are 10 by 20 pixels, so half a cell height is allowed.
        let press = |clicks: &mut Clicks, stream, time, x: f64, y: f64| {
            clicks.press(stream, time, (x, y), ((x / 10.) as usize, (y / 20.) as usize), 10.)
        };
        assert_eq!(press(&mut clicks, 1, 10, 9., 19.), (1, (0, 0)));
        // One pixel across a cell corner continues in the first cell.
        assert_eq!(press(&mut clicks, 1, 30, 10., 20.), (2, (0, 0)));
        assert_eq!(press(&mut clicks, 1, 40, 9., 25.), (3, (0, 0)));
        assert_eq!(press(&mut clicks, 1, 41, 10., 20.), (1, (1, 1)));
        clicks.motion((14., 24.), 10.);
        assert_eq!(press(&mut clicks, 1, 42, 10., 20.).0, 2);
        // Small steps cannot walk the sequence away from its first press.
        assert_eq!(press(&mut clicks, 1, 43, 21., 20.), (1, (2, 1)));
        clicks.motion((40., 20.), 10.);
        clicks.motion((21., 20.), 10.);
        assert_eq!(press(&mut clicks, 1, 44, 21., 20.).0, 1);
        assert_eq!(press(&mut clicks, 2, 50, 21., 20.).0, 1);
        assert_eq!(press(&mut clicks, 2, 399_000, 21., 20.).0, 2);
        assert_eq!(press(&mut clicks, 2, 799_000, 21., 20.).0, 1);
        assert_eq!(press(&mut clicks, 2, 0, 21., 20.).0, 1);
    }
}
