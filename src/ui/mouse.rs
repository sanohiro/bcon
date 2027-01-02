//! The pointer: dragging, clicking, scrolling and touchpad gestures.

use super::{keys::move_in_list, redraw_for_focus_change, Flow::*, Step, Turn, Ui};
use crate::constants::BELL_FLASH_DURATION_MS;
use crate::input::{self, glide::Glide, GestureAction, MouseButton, MouseEvent, ScrollAxis};
use crate::input::pointer::{Clicks, HistorySlide, WheelTarget};
use crate::pane::{self, tab::TabManager};
use crate::{drm, sgr_pixel_coords, terminal::Terminal};
use std::ops::ControlFlow::{Break, Continue};
use std::time::{Duration, Instant};

/// Bit for a button in `pointer.forced_local` (0 for buttons never forced).
fn forced_local_bit(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        _ => 0,
    }
}

impl Ui {
    /// A movement, button, wheel or gesture. Another movement of the pointer
    /// may follow in the same batch.
    pub(super) fn mouse(&mut self, mouse: &MouseEvent, more_motion: bool, tabs: &mut TabManager, turn: &Turn) -> Step {
        self.follow_pointer(mouse, more_motion, turn);
        self.drag_tab(mouse, tabs, turn)?;
        self.drag_divider(mouse, tabs, turn)?;
        // Only a local selection press can continue a click sequence.
        // Buttons consumed by a divider, tab, link or PTY interrupt it.
        let mut previous_clicks = if matches!(mouse, MouseEvent::ButtonPress { .. }) {
            std::mem::take(&mut self.pointer.clicks)
        } else {
            Default::default()
        };
        // Keep motion, wheel reports and gestures out of the application
        // while the labels own input. A click still dismisses them.
        if self.url_menu.is_some() {
            if matches!(mouse, MouseEvent::ButtonPress { .. }) {
                self.url_menu = None;
                self.redraw = true;
            }
            return Break(Next);
        }
        self.panel_mouse(mouse, tabs, turn)?;
        // Additional presses and wheel events belong to an existing
        // drag too, even over another pane, a divider or the tab strip.
        let captured = self.pointer.captured();
        if !captured {
            self.tab_bar_mouse(mouse, tabs, turn)?;
            self.focus_pane(mouse, &mut previous_clicks, tabs, turn)?;
        }
        match mouse {
            MouseEvent::Cancel => self.pointer.cancel(tabs.active_terminal()),
            // Handled before routing.
            MouseEvent::Hold(_) => {}
            MouseEvent::ButtonPress { .. } => return self.press(mouse, previous_clicks, tabs, turn),
            MouseEvent::Move { x, y } => return self.motion((x, y), captured, tabs, turn),
            MouseEvent::ButtonRelease { button, x, y } => return self.release(button, (x, y), tabs, turn),
            MouseEvent::Scroll { .. } => return self.scroll(mouse, captured, tabs, turn),
            // A button press can precede this gesture in the same batch.
            MouseEvent::Gesture(..) if captured => {}
            MouseEvent::Gesture(action, _) => return self.gesture(action, tabs, turn),
        }
        Continue(())
    }

    /// Move the pointer on screen, or bring it back.
    fn follow_pointer(&mut self, mouse: &MouseEvent, more_motion: bool, turn: &Turn) {
        // Display only the last position in a motion burst. Keep all
        // samples for selection, hit testing and PTY reports.
        // Only pointer activity restarts the timer. A finger stop or
        // a keyboard repeat should not bring the cursor back.
        if matches!(mouse, MouseEvent::Move { .. } if !more_motion)
            || matches!(mouse, MouseEvent::ButtonPress { .. } | MouseEvent::ButtonRelease { .. })
            || matches!(mouse, MouseEvent::Scroll { notches, .. } if *notches != 0.)
        {
            self.last_pointer_activity = Instant::now();
        }
        let destination = match mouse {
            MouseEvent::Move { x, y } if !more_motion => Some((*x, *y)),
            MouseEvent::ButtonPress { x, y, .. } if self.mouse_hidden => Some((*x, *y)),
            // A zero axis event only ends a finger scroll.
            MouseEvent::Scroll { x, y, notches, .. }
                if self.mouse_hidden && *notches != 0.0 => Some((*x, *y)),
            _ => None,
        };
        if let Some((x, y)) = destination.filter(|_| turn.pointer_present) {
            let pos = turn.display.cursor_position(x, y);
            // KMS rounds after rotation. The software overlay rounds
            // in logical coordinates, which differs at half pixels.
            let (old, new) = if self.hw_cursor.is_some() {
                (turn.display.cursor_position(self.mouse_x, self.mouse_y), pos)
            } else {
                ((self.mouse_x, self.mouse_y), (x, y))
            };
            if self.mouse_hidden || old.0.round() != new.0.round() || old.1.round() != new.1.round() {
                if !drm::HardwareCursor::position(&mut self.hw_cursor, pos, self.mouse_hidden) {
                    self.redraw = true;
                }
            }
            self.mouse_hidden = false;
            self.idle_hidden = false;
            (self.mouse_x, self.mouse_y) = (x, y);
        }
    }

    /// A tab held with the left button
    fn drag_tab(&mut self, mouse: &MouseEvent, tabs: &mut TabManager, turn: &Turn) -> Step {
        if let Some(mut drag) = self.pointer.tab.take() {
            match mouse {
                MouseEvent::ButtonRelease { button: MouseButton::Left, x, y } => {
                    self.redraw |= drag.target.is_some();
                    drag.motion(turn.tab_bar, *x as f32, *y as f32 >= turn.tab_bar_y);
                    if let Some(target) = drag.target {
                        self.redraw |= tabs.move_active_tab(target);
                        return Break(Restart);
                    }
                }
                MouseEvent::Move { x, y } => {
                    self.redraw |= drag.motion(turn.tab_bar, *x as f32, *y as f32 >= turn.tab_bar_y);
                    self.pointer.tab = Some(drag);
                }
                MouseEvent::Cancel => self.redraw = true,
                _ => self.pointer.tab = Some(drag),
            }
            return Break(Next);
        }
        Continue(())
    }

    /// A divider owns the pointer until release. Only the guide
    /// moves during the drag, avoiding PTY reflow on each sample.
    fn drag_divider(&mut self, mouse: &MouseEvent, tabs: &mut TabManager, turn: &Turn) -> Step {
        if let Some(mut drag) = self.pointer.divider.take() {
            match mouse {
                MouseEvent::Cancel => {
                    self.pointer.cancel(tabs.active_terminal());
                    self.redraw = true;
                }
                MouseEvent::ButtonRelease { button: MouseButton::Left, x, y } => {
                    if drag.motion(*x as f32, *y as f32) { self.pointer.clicks = Default::default(); }
                    if tabs.active_tab_mut().resize_divider(drag, turn.area, turn.cell_w, turn.cell_h) {
                        tabs.resize_terminals_to_rects(turn.cell_w, turn.cell_h);
                        tabs.active_tab_mut().mark_all_dirty();
                    }
                    self.redraw = true;
                    return Break(Restart);
                }
                _ => {
                    if let MouseEvent::Move { x, y } = mouse {
                        if drag.motion(*x as f32, *y as f32) {
                            self.pointer.clicks = Default::default();
                            self.redraw = true;
                        }
                    } else if matches!(mouse, MouseEvent::ButtonPress { .. }) {
                        self.pointer.clicks = Default::default();
                        drag.center_on_click = false;
                    }
                    self.pointer.divider = Some(drag);
                }
            }
            return Break(Next);
        }
        Continue(())
    }

    /// The notification panel takes all of the mouse
    fn panel_mouse(&mut self, mouse: &MouseEvent, tabs: &mut TabManager, turn: &Turn) -> Step {
        if self.notification_panel_open {
            let panel_x = turn.screen_w as f32 - turn.panel.width;
            match mouse {
                MouseEvent::ButtonPress { button, x, y, .. } => {
                    if *button == MouseButton::Left {
                        if (*x as f32) < panel_x {
                            self.notification_panel_open = false;
                            self.redraw = true;
                        } else {
                            let row = ((*y as f32 - turn.panel.header) / turn.panel.item) as usize;
                            if *y as f32 >= turn.panel.header && row < turn.panel.rows {
                                if let Some(&key) = self.panel_targets.get(self.notification_panel_scroll + row) {
                                    if tabs.visit_notification(key, turn.is_root, turn.area) {
                                        tabs.resize_terminals_to_rects(turn.cell_w, turn.cell_h);
                                        self.notification_panel_open = false;
                                    }
                                    self.redraw = true;
                                    return Break(Restart);
                                }
                            }
                        }
                    }
                    return Break(Next);
                }
                MouseEvent::Scroll { axis: ScrollAxis::Vertical, notches, x, stream, .. } => {
                    let steps = self.pointer.wheel(WheelTarget::Notifications, *stream).menu_steps(*notches);
                    if *notches == 0.0 { return Break(Next); }
                    if (*x as f32) >= panel_x {
                        self.redraw |= move_in_list(&mut self.notification_panel_scroll, self.panel_targets.len(), steps as isize);
                    } else {
                        // Scroll outside panel: close panel
                        self.notification_panel_open = false;
                        self.redraw = true;
                    }
                    return Break(Next);
                }
                // Other events, including horizontal scrolling, are consumed by the panel.
                _ => {
                    return Break(Next);
                }
            }
        }
        Continue(())
    }

    /// Choose, scroll and pick up tabs.
    fn tab_bar_mouse(&mut self, mouse: &MouseEvent, tabs: &mut TabManager, turn: &Turn) -> Step {
        if turn.tab_bar_visible {
            match mouse {
                MouseEvent::ButtonPress { button, x, y, .. } if *y as f32 >= turn.tab_bar_y => {
                    if *button == MouseButton::Left {
                        if let Some(idx) = turn.tab_bar.hit(*x as f32) {
                            self.redraw |= tabs.select_tab(idx);
                            self.pointer.tab = Some(pane::tab_bar::TabDrag::new(tabs, *x as f32));
                            return Break(Restart);
                        }
                    }
                    return Break(Next);
                }
                MouseEvent::Move { y, .. } if *y as f32 >= turn.tab_bar_y => return Break(Next),
                MouseEvent::Scroll { axis, notches, y, stream, .. } if *y as f32 >= turn.tab_bar_y => {
                    let steps = self.pointer.tab_steps(*axis, *stream, *notches);
                    if steps != 0 {
                        let idx = tabs.active_tab.saturating_add_signed(steps as isize)
                            .min(tabs.tab_count() - 1);
                        self.redraw |= tabs.select_tab(idx);
                        return Break(Restart);
                    }
                    return Break(Next);
                }
                _ => {}
            }
        }
        Continue(())
    }

    /// A click in another pane only chooses it, and one between panes takes the
    /// divider. Hover and wheel follow the pointer without changing the focus.
    fn focus_pane(&mut self, mouse: &MouseEvent, previous_clicks: &mut Clicks, tabs: &mut TabManager, turn: &Turn) -> Step {
        if let MouseEvent::ButtonPress { button, x, y, stream, time } = mouse {
            if turn.multi_pane() {
                let Some(&(pid, _)) = turn.pane_at(*x, *y) else {
                    if *button == MouseButton::Left {
                        self.pointer.divider = tabs.active_tab().grab_divider(*x as f32, *y as f32, turn.cell_w, turn.cell_h);
                        if let Some(drag) = &mut self.pointer.divider {
                            self.pointer.clicks = std::mem::take(previous_clicks);
                            self.pointer.clicks.press_divider(*stream, *time, drag);
                            self.redraw = true;
                        }
                    }
                    return Break(Next);
                };
                if pid != turn.pane {
                    tabs.active_tab_mut().focus(pid);
                    redraw_for_focus_change(tabs.active_tab_mut());
                    self.redraw = true;
                    return Break(Restart);
                }
            }
        }
        Continue(())
    }

    /// A button goes to the application, or it selects, pastes or opens a link.
    fn press(&mut self, mouse: &MouseEvent, previous_clicks: Clicks, tabs: &mut TabManager, turn: &Turn) -> Step {
        let MouseEvent::ButtonPress { button, x, y, stream, time } = mouse else { return Continue(()) };
        let (mouse_offset_x, mouse_offset_y) = turn.mouse_offset;
        let term = tabs.active_terminal_mut();
        let last_col = term.grid.cols().saturating_sub(1);
        let last_row = term.grid.rows().saturating_sub(1);
        // Account for terminal margin when converting to cell coordinates
        let col = ((*x - mouse_offset_x).max(0.0) / turn.cell_w as f64) as usize;
        let row = ((*y - mouse_offset_y).max(0.0) / turn.cell_h as f64) as usize;

        // Ctrl+Alt+drag selects a rectangle
        let block = self.mouse_mods.ctrl && self.mouse_mods.alt;
        // Ctrl+Left click: Copy URL to clipboard
        if self.mouse_mods.ctrl && !block && *button == MouseButton::Left {
            let clamped_row = row.min(last_row);
            let clamped_col = col.min(last_col);
            if let Some(url) = term.detect_url_at(clamped_row, clamped_col) {
                term.copy_url_to_clipboard(&url);
                // Visual feedback with bell flash
                self.bell_flash_until = Some(
                    Instant::now()
                        + Duration::from_millis(BELL_FLASH_DURATION_MS),
                );
                self.redraw = true;
                return Break(Next);
            }
            // Outside a link let a tracking application handle Ctrl+click.
            if !term.mouse_mode_enabled() { return Break(Next); }
        }

        // Shift+Left/Middle overrides the app's mouse reporting
        // so text can still be selected and pasted.
        let position = term.live_mouse_position(col.min(last_col), row.min(last_row),
            sgr_pixel_coords(term, *x, *y, mouse_offset_x, mouse_offset_y));
        let mouse_mode = term.mouse_mode_enabled() && position.is_some();
        let bit = forced_local_bit(*button);
        if !mouse_mode || self.mouse_mods.shift {
            self.pointer.forced_local |= bit;
        } else {
            self.pointer.forced_local &= !bit;
        }
        let report_to_app = mouse_mode && self.pointer.forced_local & bit == 0;
        if let Some((col, row, pixels)) = position.filter(|_| report_to_app) {
            if *button == MouseButton::Left {
                self.pointer.drag = None;
            }
            self.pointer.position = (col, row, pixels);
            if term.send_mouse_press(
                *button as u8 | self.mouse_mods.bits(), col, row, pixels,
            ).unwrap_or(false) {
                self.pointer.held.retain(|held| held != button);
                self.pointer.held.push(*button);
            }
        } else if *button == MouseButton::Left {
            self.pointer.clicks = previous_clicks;
            let (click_count, (clamped_col, clamped_row)) = self.pointer.clicks.press(*stream, *time,
                (*x, *y), (col.min(last_col), row.min(last_row)), turn.cell_h as f64 / 2.0);

            // A click that only removes a selection does nothing else.
            self.pointer.plain_click = click_count == 1 && term.selection.is_none()
                && !self.mouse_mods.ctrl && !self.mouse_mods.shift && !self.mouse_mods.alt;
            term.clear_selection();
            match click_count {
                2 if !block => {
                    // Double click: Word selection
                    term.select_word(clamped_row, clamped_col,
                        &turn.cfg.mouse.word_delimiters, turn.cfg.mouse.select_quoted);
                    self.pointer.drag = None;
                }
                3 if !block => {
                    // Triple click: Line selection
                    term.select_line(clamped_row);
                    self.pointer.drag = None;
                }
                _ => {
                    // Single click: Start normal selection
                    term.start_selection(clamped_row, clamped_col, block);
                    self.pointer.drag = Some(input::pointer::Drag::new(term, clamped_row, clamped_col, block));
                }
            }
        }

        if *button == MouseButton::Middle && !report_to_app && turn.cfg.mouse.paste_on_middle_click {
            // Middle button: Paste (mouse mode off, or Shift held)
            self.redraw |= self.paste(term, false, turn);
        }
        // Only local selection always changes pixels. Paste
        // schedules its own redraw when it changes the view.
        self.redraw |= !report_to_app && *button == MouseButton::Left;
        Continue(())
    }

    /// Extend a selection, or report the position to the application.
    fn motion(&mut self, (x, y): (&f64, &f64), captured: bool, tabs: &mut TabManager, turn: &Turn) -> Step {
        let (mouse_offset_x, mouse_offset_y) = turn.mouse_offset;
        let term = tabs.active_terminal_mut();
        let last_col = term.grid.cols().saturating_sub(1);
        let last_row = term.grid.rows().saturating_sub(1);
        // A local selection drag (including Shift-forced) takes
        // precedence over reporting motion to the app.
        if let Some(drag) = &mut self.pointer.drag {
            let col = ((*x - mouse_offset_x).max(0.0) / turn.cell_w as f64) as usize;
            let row = ((*y - mouse_offset_y).max(0.0) / turn.cell_h as f64) as usize;
            self.pointer.clicks.motion((*x, *y), turn.cell_h as f64 / 2.0);
            // A horizontal selection in the first/last row must not
            // scroll. Arm only in the outer quarter of a cell.
            let y = *y - mouse_offset_y;
            let bottom = (last_row + 1) as f64 * turn.cell_h as f64;
            let band = (turn.cell_h as f64 * 0.25).max(1.0);
            let in_pane = !turn.multi_pane() || (*x >= mouse_offset_x && col <= last_col
                && y >= 0.0 && y < bottom);
            let inside = in_pane && (y < band || y >= bottom - band);
            let now = Instant::now();
            if drag.valid(term) {
                drag.motion(row.min(last_row), col.min(last_col), inside, now);
                self.redraw |= drag.update(term, now);
            }
        } else if self.pointer.forced_local == 0 {
            let report = |target: &Terminal, ox: f64, oy: f64| {
                let col = (((*x - ox).max(0.0) / turn.cell_w as f64) as usize)
                    .min(target.grid.cols().saturating_sub(1));
                let row = (((*y - oy).max(0.0) / turn.cell_h as f64) as usize)
                    .min(target.grid.rows().saturating_sub(1));
                let pixels = sgr_pixel_coords(target, *x, *y, ox, oy);
                let (col, row, pixels) = target.live_mouse_position(col, row, pixels)?;
                let _ = target.send_mouse_move(col, row,
                    self.pointer.held.last().map(|b| *b as u8), self.mouse_mods.bits(), pixels);
                Some((col, row, pixels))
            };
            if turn.multi_pane() && !captured {
                let Some((pid, rect)) = turn.pane_at(*x, *y) else { return Break(Next) };
                let target = &tabs.active_tab().panes[pid].terminal;
                if target.mouse_mode_enabled() {
                    let _ = report(target, rect.x as f64, rect.y as f64);
                }
            } else if term.mouse_mode_enabled() {
                if let Some(point) = report(term, mouse_offset_x, mouse_offset_y) {
                    self.pointer.position = point;
                }
            }
        }
        Continue(())
    }

    /// Complete what the press began, in the application or here.
    fn release(&mut self, button: &MouseButton, (x, y): (&f64, &f64), tabs: &mut TabManager, turn: &Turn) -> Step {
        let (mouse_offset_x, mouse_offset_y) = turn.mouse_offset;
        let term = tabs.active_terminal_mut();
        let last_col = term.grid.cols().saturating_sub(1);
        let last_row = term.grid.rows().saturating_sub(1);
        // Account for terminal margin when converting to cell coordinates
        let col = ((*x - mouse_offset_x).max(0.0) / turn.cell_w as f64) as usize;
        let row = ((*y - mouse_offset_y).max(0.0) / turn.cell_h as f64) as usize;

        // Send to PTY if mouse mode is enabled, unless the press
        // was handled locally (the app never saw it)
        let bit = forced_local_bit(*button);
        let forced_local = self.pointer.forced_local & bit != 0;
        self.pointer.forced_local &= !bit;
        // Focus changes already released the old pane's buttons.
        // Ignore unmatched releases, including clicks consumed by the UI.
        if !forced_local && !self.pointer.held.contains(button) {
            return Break(Next);
        }
        if !forced_local {
            let pixel_coords = sgr_pixel_coords(term, *x, *y, mouse_offset_x, mouse_offset_y);
            // A captured drag may end over history. Balance the press
            // at the last live point, as on focus loss.
            let (col, row, pixels) = term.live_mouse_position(
                col.min(last_col), row.min(last_row), pixel_coords,
            ).unwrap_or(self.pointer.position);
            self.pointer.position = (col, row, pixels);
            let _ = term.send_mouse_release(*button as u8 | self.mouse_mods.bits(), col, row, pixels);
        } else if *button == MouseButton::Left {
            // Left button release: Confirm selection + auto copy
            if let Some(drag) = self.pointer.drag.take() {
                if drag.valid(term) {
                    let cm = &drag.selection;
                    let end = term.grid.scrollback_total().saturating_sub(term.scroll_offset as u64)
                        + cm.cursor_row as u64;
                    if (cm.anchor_row, cm.anchor_col) == (end, cm.cursor_col) {
                        term.clear_selection();
                        self.redraw = true;
                        if self.pointer.plain_click && turn.cfg.mouse.click_to_move {
                            term.click_prompt(cm.cursor_row, cm.cursor_col);
                        }
                    } else {
                        term.copy_selection();
                    }
                }
            } else if let Some(sel) = &term.selection {
                if sel.anchor_row == sel.end_row && sel.anchor_col == sel.end_col {
                    // Clear even if the press was already displayed.
                    term.clear_selection();
                    self.redraw = true;
                } else {
                    term.copy_selection();
                }
            }
        }
        // A left release also ends a local selection drag.
        if *button == MouseButton::Left {
            self.pointer.drag = None;
        }
        self.pointer.held.retain(|held| held != button);
        Continue(())
    }

    /// Wheel and two fingers
    fn scroll(&mut self, mouse: &MouseEvent, captured: bool, tabs: &mut TabManager, turn: &Turn) -> Step {
        let MouseEvent::Scroll { axis, finger, lines, notches, release, x, y, stream, at } = mouse else { return Continue(()) };
        let (mouse_offset_x, mouse_offset_y) = turn.mouse_offset;
        let mut term = tabs.active_terminal_mut();
        let (mouse_offset_x, mouse_offset_y, target) = if turn.multi_pane() && !captured {
            let Some((pid, rect)) = turn.pane_at(*x, *y) else { return Break(Next) };
            term = &mut tabs.active_tab_mut().panes.get_mut(pid).unwrap().terminal;
            (rect.x as f64, rect.y as f64, *pid)
        } else { (mouse_offset_x, mouse_offset_y, turn.pane) };
        let last_col = term.grid.cols().saturating_sub(1);
        let last_row = term.grid.rows().saturating_sub(1);
        // Account for terminal margin when converting to cell coordinates
        let col = ((*x - mouse_offset_x).max(0.0) / turn.cell_w as f64) as usize;
        let row = ((*y - mouse_offset_y).max(0.0) / turn.cell_h as f64) as usize;

        // Keep scrolling local until the live screen is restored.
        let use_mouse_wheel = term.mouse_mode_enabled() && term.scroll_offset == 0;

        // Some wheels report parts of a notch. Follow them by pixels too.
        let smooth = *finger || notches.fract() != 0.0
            || self.history_slide.as_ref().is_some_and(|s| s.stream == *stream);
        if smooth && *axis == ScrollAxis::Vertical && !use_mouse_wheel
            && !term.grid.is_alternate_screen() && term.search.is_none()
            && term.copy_mode.is_none() && term.selection.is_none()
            && self.pointer.drag.is_none()
        {
            let now = Instant::now();
            if *lines == 0.0 {
                if *finger {
                    let unshown = self.glide.take().map_or(0.0, |g| g.unshown());
                    self.redraw |= HistorySlide::scroll(&mut self.history_slide, term, target, *stream,
                        (*x, *y), unshown, turn.cell_h as f64).0;
                    let clipped = self.history_slide.as_ref().map_or(0.0, |s| s.clipped);
                    let (speed, rest) = release.filter(|_| turn.cfg.touchpad.kinetic_scroll).unwrap_or_default();
                    // The fingers last moved one report ago. Cover that time too, so
                    // that no frame stands still, but do not jump after a longer rest.
                    let rest = rest.min(Duration::from_millis(16));
                    self.glide = Glide::new(target, *stream, (*x, *y), input::glide::boost(speed, self.caught.take(), now),
                        clipped, now.checked_sub(rest).unwrap_or(now));
                    self.glide_next = now;
                }
                return Break(Next);
            }
            if *finger && self.glide.as_mut().is_some_and(|g| g.report(*lines, *at)) {
                return Break(Next);
            }
            self.caught = self.glide.take().and_then(|g| g.caught(now)).or(self.caught);
            if *finger {
                self.glide = Some(Glide::follow(target, *stream, (*x, *y), *lines, *at));
                self.glide_next = now;
                return Break(Next);
            }
            self.redraw |= HistorySlide::scroll(&mut self.history_slide, term, target, *stream,
                (*x, *y), *lines, turn.cell_h as f64).0;
            if let Some(slide) = &self.history_slide {
                self.glide_next = now + Duration::from_millis(300);
                self.glide = Some(Glide::align(target, *stream, (*x, *y), *lines, slide.clipped, self.glide_next));
            }
            return Break(Next);
        }
        let alternate = !use_mouse_wheel && term.grid.is_alternate_screen()
            && term.grid.modes.alternate_scroll && *axis == ScrollAxis::Vertical
            && term.search.is_none() && term.copy_mode.is_none() && self.pointer.drag.is_none();
        let report = use_mouse_wheel || alternate;
        let amount = if report { *notches } else { *lines };
        let wheel = self.pointer.wheel(WheelTarget::Pane(target), *stream);
        let steps = if *finger && report && *axis == ScrollAxis::Vertical {
            wheel.finger_steps(amount)
        } else {
            wheel.steps(*axis, amount, report)
        };
        if steps != 0 && use_mouse_wheel {
            let pixel = sgr_pixel_coords(term, *x, *y, mouse_offset_x, mouse_offset_y);
            let button = match (axis, steps > 0) {
                (ScrollAxis::Vertical, false) => 64,
                (ScrollAxis::Vertical, true) => 65,
                (ScrollAxis::Horizontal, false) => 66,
                (ScrollAxis::Horizontal, true) => 67,
            };
            for _ in 0..steps.unsigned_abs() {
                let _ = term.send_mouse_press(button | self.mouse_mods.bits(), col.min(last_col), row.min(last_row), pixel);
            }
        } else if steps != 0 && alternate {
            let prefix = if term.grid.application_cursor_keys() { b'O' } else { b'[' };
            let arrow = if steps > 0 { b'B' } else { b'A' };
            for _ in 0..steps.unsigned_abs() {
                let _ = term.write_to_pty(&[0x1b, prefix, arrow]);
            }
        } else if steps != 0 {
            self.redraw |= if steps > 0 { term.scroll_forward(steps as usize) }
                else { term.scroll_back(steps.unsigned_abs() as usize) };
            // A drag keeps its anchor even after it leaves the view.
            if let Some(drag) = &self.pointer.drag { term.project_drag(&drag.selection); }
        }
        Continue(())
    }

    /// Swipe to another tab, pinch for the font size.
    fn gesture(&mut self, action: &GestureAction, tabs: &mut TabManager, turn: &Turn) -> Step {
        match action {
            GestureAction::SwipeNextTab => {
                self.redraw |= tabs.next_tab(true);
                return Break(Restart);
            }
            GestureAction::SwipePrevTab => {
                self.redraw |= tabs.prev_tab(true);
                return Break(Restart);
            }
            GestureAction::PinchZoom(scale) => {
                let new_delta = if *scale > 1.0 {
                    turn.font_size_delta + 2
                } else {
                    turn.font_size_delta - 2
                };
                return Break(FontSize(new_delta));
            }
        }
    }
}
