//! What a key does in bcon, and sending it to an application.

use super::{redraw_for_focus_change, Flow::*, HintPicker, Keys, PendingClose, Step, Turn, Ui};
use crate::input::{self, evdev::RawKeyEvent, glide::Glide, pointer::{HistorySlide, MouseModifiers}, KeyAction};
use crate::pane::{tab::TabManager, Direction, NavDirection};
use crate::terminal::{self, Terminal};
use crate::{configure_terminal, constants::ECHO_GRACE_MS, hints, history_file, latency, new_term_setup, overlay, refresh_period};
use log::{info, warn};
use std::ops::ControlFlow::{Break, Continue};
use std::time::{Duration, Instant};
use xkbcommon::xkb::keysyms;

impl Ui {
    /// A key that is no shortcut for the display or another console
    pub(super) fn key(&mut self, raw: &RawKeyEvent, keys: &Keys, tabs: &mut TabManager, turn: &Turn) -> Step {
        // Update modifier state for mouse handling
        self.mouse_mods = MouseModifiers { ctrl: raw.mods_ctrl, shift: raw.mods_shift, alt: raw.mods_alt };
        if !raw.is_press { return self.key_up(raw, tabs, turn); }
        if turn.cfg.mouse.hide_when_typing && !self.pointer.captured() && raw.is_typing()
            && (!self.mouse_hidden || self.idle_hidden)
        {
            self.idle_hidden = false;
            if !self.mouse_hidden {
                self.mouse_hidden = true;
                if let Some(cursor) = &self.hw_cursor { cursor.hide(); } else { self.redraw = true; }
            }
        }
        self.label_key(raw, tabs, turn)?;
        self.table_key(raw, keys, tabs, turn)?;
        self.compose_key(raw, tabs, turn)?;
        let term = tabs.active_terminal_mut();
        if !self.cursor_blink_visible && term.cursor_blinks_in_view() {
            self.echo_wait_until.get_or_insert_with(|| Instant::now() + Duration::from_millis(ECHO_GRACE_MS));
        }
        self.last_blink_toggle = Instant::now();
        self.cursor_blink_visible = true;
        self.panel_key(raw, keys, tabs, turn)?;
        self.history_key(raw, keys, tabs, turn)?;
        self.terminal_key(raw, keys, tabs, turn)?;
        self.pane_key(raw, keys, tabs, turn)?;
        self.tab_key(raw, keys, tabs, turn)?;
        let term = tabs.active_terminal_mut();
        // Pane bindings take priority (Vim uses Ctrl+Shift+J for down).
        if raw.matches_binding(&keys.bindings.ime_toggle) {
            return Break(if raw.action == KeyAction::Press { ToggleIme } else { Next });
        }
        if raw.matches_binding(&keys.bindings.copy_mode) {
            if raw.action == KeyAction::Repeat { return Break(Next); }
            if term.copy_mode.is_none() {
                term.enter_copy_mode();
                self.redraw = true;
            }
            return Break(Next);
        }
        if term.copy_mode.is_some() && term.search.is_none() { return self.copy_mode_key(raw, term); }
        self.search_bar_key(raw, keys, tabs, turn)?;
        self.view_key(raw, keys, tabs, turn)?;
        // An action that cannot run now, such as resizing without a
        // split, must not type its key into the application.
        if self.key_mode.is_some() { return Break(Next); }
        self.send_key(raw, tabs, turn)
    }

    /// Send a release to where the press went.
    fn key_up(&mut self, raw: &RawKeyEvent, tabs: &mut TabManager, turn: &Turn) -> Step {
        let term = tabs.active_terminal_mut();
        if let Some(owner) = self.search_keys.get(&raw.keycode) {
            if *owner == turn.ime_target && turn.ime.is_some_and(|ic| !ic.send_key(raw)) {
                return Break(Retry);
            }
            self.search_keys.remove(&raw.keycode);
            return Break(Next);
        }
        if let Some(&owner) = self.key_owners.get(&raw.keycode).filter(|&&id| id != turn.pane) {
            if let Some(pane) = tabs.tabs.iter_mut().find_map(|tab| tab.panes.get_mut(&owner)) {
                // Never route a background release through the focused IME.
                dispatch_key(&mut pane.terminal, None, raw);
            }
            self.key_owners.remove(&raw.keycode);
            return Break(Next);
        }
        if self.key_owners.contains_key(&raw.keycode) && !dispatch_key(term, turn.ime.filter(|_| !turn.ime_target.1.is_some()), raw) {
            return Break(Retry);
        }
        self.key_owners.remove(&raw.keycode);
        Break(Next)
    }

    /// Labels on screen take every key until one is chosen.
    fn label_key(&mut self, raw: &RawKeyEvent, tabs: &mut TabManager, turn: &Turn) -> Step {
        let term = tabs.active_terminal_mut();
        if let Some(HintPicker { owner, hints }) = &mut self.url_menu {
            if *owner != turn.pane {
                self.url_menu = None;
            } else {
                if input::is_modifier_keysym(raw.keysym) || raw.action == KeyAction::Repeat {
                    return Break(Next);
                }
                self.redraw = true;
                let letter = raw.latin_letter().filter(|_| !raw.mods_ctrl && !raw.mods_alt && !raw.mods_super);
                if let Some(text) = letter.and_then(|letter| hints.press(letter)) {
                    term.copy_url_to_clipboard(text);
                    self.url_menu = None;
                    if raw.mods_shift { self.redraw |= self.paste(term, false, turn); }
                } else if raw.keysym == keysyms::KEY_BackSpace {
                    hints.erase();
                } else if letter.is_none() {
                    self.url_menu = None;
                }
                return Break(Next);
            }
        }
        Continue(())
    }

    /// Keys of a table, and the prefix that opens it
    fn table_key(&mut self, raw: &RawKeyEvent, keys: &Keys, tabs: &mut TabManager, turn: &Turn) -> Step {
        let term = tabs.active_terminal_mut();
        // A direction for swapping needs no key in the table.
        if let Some(table) = keys.table.filter(|_| keys.swap.is_none()) {
            use KeyAction::Repeat;
            if input::is_modifier_keysym(raw.keysym) { return Break(Next); }
            let escape = raw.keysym == keysyms::KEY_Escape && !raw.mods_alt && !raw.mods_super;
            if !escape && table.keys.matches(raw) {
                if table.once {
                    self.cancel.repeat = true;
                    self.key_mode = self.key_mode.map(|(index, _)| (index, true));
                }
            } else {
                // A second prefix leaves the table and goes to the application.
                let prefix = raw.matches_binding(&table.enter);
                let other = turn.tables.iter().position(|table| raw.matches_binding(&table.enter));
                if let Some(index) = other.filter(|_| raw.action == KeyAction::Press && !escape && !prefix) {
                    self.cancel.repeat = true;
                    self.key_mode = Some((index, false));
                    self.redraw = true;
                    return Break(Next);
                }
                if raw.action != Repeat && (escape || prefix || table.once) {
                    self.key_mode = None;
                    self.redraw = true;
                }
                if raw.action == Repeat || !prefix {
                    self.cancel.repeat = true;
                    return Break(Next);
                }
            }
        } else if keys.table.is_none() && raw.action == KeyAction::Press && !self.notification_panel_open
            && term.search.is_none() && term.copy_mode.is_none()
        {
            if let Some(index) = turn.tables.iter().position(|table| raw.matches_binding(&table.enter)) {
                self.cancel.repeat = true;
                self.compose.reset();
                self.key_mode = Some((index, false));
                self.redraw = true;
                return Break(Next);
            }
        }
        Continue(())
    }

    /// Dead keys and Compose sequences, unless an input method does them
    fn compose_key(&mut self, raw: &RawKeyEvent, tabs: &mut TabManager, turn: &Turn) -> Step {
        let term = tabs.active_terminal_mut();
        if raw.mods_ctrl || raw.mods_alt {
            self.compose.reset();
        } else if turn.ime.is_none() && (turn.ime_target.1.is_some() || term.copy_mode.is_none()) && self.url_menu.is_none() && !self.notification_panel_open {
            if let Some(text) = self.compose.feed(raw.keysym, raw.action == KeyAction::Repeat) {
                if !text.is_empty() {
                    if turn.ime_target.1.is_some() {
                        term.append_search_text(&text);
                    } else {
                        term.follow_input();
                        let _ = term.write_to_pty(text.as_bytes());
                    }
                    self.redraw = true;
                }
                return Break(Next);
            }
        }
        Continue(())
    }

    /// The notification panel: recognized keys are consumed, others close it
    /// and keep their meaning.
    fn panel_key(&mut self, raw: &RawKeyEvent, keys: &Keys, tabs: &mut TabManager, turn: &Turn) -> Step {
        let term = tabs.active_terminal_mut();
        // Notification panel toggle (configurable)
        // Modal overlay — opens even during copy mode (higher z-order)
        if raw.matches_binding(&keys.bindings.notification_panel) {
            if raw.action == KeyAction::Repeat { return Break(Next); }
            self.pointer.cancel(term);
            self.cancel.gesture = true;
            self.notification_panel_open = !self.notification_panel_open;
            self.panel_targets.clear();
            self.notification_panel_scroll = 0;
            self.redraw = true;
            return Break(Next);
        }

        // Notification panel key handling (modal)
        // Recognized keys are consumed; unrecognized keys close the panel and fall through
        if self.notification_panel_open {
            use xkbcommon::xkb::keysyms as key;
            let page = turn.panel.rows.max(1) as isize;
            let steps = match raw.keysym {
                key::KEY_Down => 1,
                key::KEY_Up => -1,
                key::KEY_Page_Down => page,
                key::KEY_Page_Up => -page,
                _ => 0,
            };
            if steps != 0 {
                self.redraw |= move_in_list(&mut self.notification_panel_scroll, self.panel_targets.len(), steps);
                return Break(Next);
            }
            let consumed = match raw.keysym {
                keysyms::KEY_Escape => {
                    self.notification_panel_open = false;
                    true
                }
                keysyms::KEY_Return
                | keysyms::KEY_KP_Enter => {
                    if raw.action != KeyAction::Press { return Break(Next); }
                    if let Some(&key) = self.panel_targets.get(self.notification_panel_scroll) {
                        self.cancel.repeat = true;
                        if tabs.visit_notification(key, turn.is_root, turn.area) {
                            tabs.resize_terminals_to_rects(turn.cell_w, turn.cell_h);
                            self.notification_panel_open = false;
                        }
                        self.redraw = true;
                        return Break(Restart);
                    }
                    true
                }
                keysyms::KEY_c => {
                    let active_uid = term.logged_in_uid();
                    tabs.clear_notifications(turn.is_root);
                    self.toasts.retain(|t| {
                        turn.is_root && t.owner.is_some_and(|uid| Some(uid) != active_uid)
                    });
                    self.panel_targets.clear();
                    self.notification_panel_scroll = 0;
                    self.redraw = true;
                    return Break(Restart);
                }
                _ => {
                    if input::is_modifier_keysym(raw.keysym) { return Break(Next); }
                    // Unrecognized key: close panel and fall through
                    self.notification_panel_open = false;
                    false
                }
            };
            self.redraw = true;
            if consumed {
                return Break(Next);
            }
            // Fall through to normal key handling
        }
        Continue(())
    }

    /// Move through the history.
    fn history_key(&mut self, raw: &RawKeyEvent, keys: &Keys, tabs: &mut TabManager, turn: &Turn) -> Step {
        let term = tabs.active_terminal_mut();
        // Without a prompt or mark to go to, the application gets the key.
        let previous = raw.matches_binding(&keys.bindings.previous_prompt);
        if (previous || raw.matches_binding(&keys.bindings.next_prompt)) && term.grid.has_prompt_history() {
            let offset = term.grid.prompt_offset(term.scroll_offset, previous);
            if offset != term.scroll_offset {
                term.move_view(offset);
                term.clear_selection();
                self.redraw = true;
            }
            return Break(Next);
        }
        // Scroll by half a page (configurable)
        let back = raw.matches_binding(&keys.bindings.scroll_up);
        if back || raw.matches_binding(&keys.bindings.scroll_down) {
            let rows = (term.grid.rows() / 2).max(1);
            if turn.cfg.terminal.smooth_scroll && !term.grid.is_alternate_screen() && !term.mouse_mode_enabled()
                && term.search.is_none() && term.copy_mode.is_none() && term.selection.is_none()
            {
                let now = Instant::now();
                let left = self.glide.take().and_then(|g| g.left()).unwrap_or(0.0);
                let rows = if back { -(rows as f64) } else { rows as f64 };
                let at = turn.pointer_at;
                // Show the first part of the way in this frame.
                let interval = refresh_period(turn.display);
                let mut step = Glide::page(turn.pane, at, rows, left, now.checked_sub(interval).unwrap_or(now));
                let (changed, stuck) = HistorySlide::scroll(&mut self.history_slide, term, step.pane, step.stream,
                    at, step.advance(now), turn.cell_h as f64);
                self.redraw |= changed;
                self.glide = (!stuck).then_some(step);
                self.glide_next = now + interval * 3 / 4;
            } else {
                self.redraw |= if back { term.scroll_back(rows) } else { term.scroll_forward(rows) };
                if let Some(drag) = &self.pointer.drag { term.project_drag(&drag.selection); }
            }
            return Break(Next);
        }
        Continue(())
    }

    /// Copy, paste and other actions on the text of the pane
    fn terminal_key(&mut self, raw: &RawKeyEvent, keys: &Keys, tabs: &mut TabManager, turn: &Turn) -> Step {
        let term = tabs.active_terminal_mut();
        // Copy (configurable)
        if raw.matches_binding(&keys.bindings.copy) {
            if raw.action == KeyAction::Repeat { return Break(Next); }
            term.copy_selection();
            return Break(Next);
        }

        if raw.matches_binding(&keys.bindings.copy_path) {
            if raw.action == KeyAction::Press && !term.copy_path() {
                term.grid.bell_triggered = true;
            }
            return Break(Next);
        }
        if raw.matches_binding(&keys.bindings.copy_last_output) {
            if raw.action == KeyAction::Repeat { return Break(Next); }
            if let Some(text) = term.last_output_text() {
                term.set_clipboard(text);
            }
            return Break(Next);
        }

        // Paste (configurable)
        let single_line = raw.matches_binding(&keys.bindings.paste_single_line);
        if single_line || raw.matches_binding(&keys.bindings.paste) {
            if raw.action == KeyAction::Press {
                self.redraw |= self.paste(term, single_line, turn);
            }
            return Break(Next);
        }

        // Screenshot (configurable)
        if raw.matches_binding(&keys.bindings.screenshot) {
            if raw.action == KeyAction::Repeat { return Break(Next); }
            // Set screenshot flag (execute after rendering)
            self.screenshot_request = Some(turn.pane);
            self.redraw = true;
            return Break(Next);
        }

        // Reset terminal modes (configurable)
        if raw.matches_binding(&keys.bindings.reset_terminal) {
            if raw.action == KeyAction::Repeat { return Break(Next); }
            term.reset_enhanced_modes();
            info!("Terminal modes reset by user");
            self.redraw = true;
            return Break(Next);
        }

        if raw.matches_binding(&keys.bindings.clear_history) {
            if raw.action == KeyAction::Press { self.redraw |= term.clear_history(); }
            return Break(Next);
        }

        if raw.matches_binding(&keys.bindings.history_file) {
            // The path belongs to the application, not to an open search bar.
            if raw.action == KeyAction::Press && self.history_job.is_none() && term.search.is_none() {
                let uid = if turn.is_root { term.logged_in_uid() } else { None };
                match history_file::save(term.history_text(), uid) {
                    Ok(job) => self.history_job = Some((turn.pane, job)),
                    Err(e) => warn!("Cannot save the history: {e}"),
                }
            }
            return Break(Next);
        }

        // Notification mute toggle
        if raw.matches_binding(&keys.bindings.notification_mute) {
            if raw.action == KeyAction::Repeat { return Break(Next); }
            self.notification_muted = !self.notification_muted;
            info!(
                "Notifications {}",
                if self.notification_muted {
                    "muted"
                } else {
                    "unmuted"
                }
            );
            self.redraw = true;
            return Break(Next);
        }
        Continue(())
    }

    /// Open, close, arrange and choose panes.
    fn pane_key(&mut self, raw: &RawKeyEvent, keys: &Keys, tabs: &mut TabManager, turn: &Turn) -> Step {
        let has_split = tabs.active_tab().pane_count() > 1;
        let can_swap = has_split && !tabs.is_zoomed();
        let can_join = !has_split && tabs.active_tab > 0;
        let term = tabs.active_terminal_mut();
        // A service pane without an identified user would spawn
        // an independent login prompt without a verified VT.

        let split = if raw.matches_binding(&keys.bindings.split_right) {
            Some(Direction::Horizontal)
        } else if raw.matches_binding(&keys.bindings.split_down) {
            Some(Direction::Vertical)
        } else {
            None
        };
        if let Some(direction) = split {
            if raw.action == KeyAction::Repeat { return Break(Next); }
            let user = term.pane_user(turn.cfg.terminal.inherit_cwd);
            if turn.persistent_login && user.is_none() { return Break(Next); }
            let share = user.is_some() || !turn.is_root;
            let Some(rect) = tabs.active_tab().split_rect(direction, turn.cell_w, turn.cell_h) else {
                return Break(Restart);
            };
            let size = ((rect.width / turn.cell_w).floor().max(1.) as usize,
                        (rect.height / turn.cell_h).floor().max(1.) as usize);
            let new_term = Terminal::spawn(size, (turn.cell_w as u32, turn.cell_h as u32),
                turn.cfg.terminal.scrollback_lines, &turn.cfg.terminal.term_env, turn.extra_env, user);
            if let Ok(new_term) = new_term.inspect_err(|e| warn!("Cannot open pane: {e:#}")) {
                new_term_setup(turn.cfg, tabs, new_term,
                    direction, share, turn.area, turn.cell_w, turn.cell_h);
            }
            tabs.active_tab_mut().mark_all_dirty();
            self.redraw = true;
            return Break(Restart);
        }
        if raw.matches_binding(&keys.bindings.close_pane) {
            if raw.action != KeyAction::Press { return Break(Next); }
            if !tabs.close_active_pane(turn.area) {
                if turn.persistent_login {
                    self.close_login = true;
                    return Break(Restart);
                }
                info!("Last pane closed, exiting");
                return Break(Exit);
            }
            tabs.resize_terminals_to_rects(turn.cell_w, turn.cell_h);
            tabs.active_tab_mut().mark_all_dirty();
            self.redraw = true;
            return Break(Restart);
        }
        if can_swap && raw.matches_binding(&keys.bindings.swap_pane) {
            if raw.action != KeyAction::Press { return Break(Next); }
            self.cancel.repeat = true;
            let deadline = Instant::now() + Duration::from_secs(4);
            self.pending_swap = Some((turn.pane, deadline));
            self.toasts.push(overlay::Toast {
                live: None,
                owner: if turn.is_root { term.logged_in_uid() } else { None },
                title: "Swap pane".into(),
                body: "Choose an arrow or press Esc".into(),
                urgency: 0, show_until: deadline,
            });
            self.redraw = true;
            return Break(Next);
        }
        if let Some(direction) = keys.swap.or_else(|| {
            keys.bindings.swap.iter().find(|(_, keys)| raw.matches_binding(keys))
                .map(|(direction, _)| *direction)
        }) {
            if raw.action != KeyAction::Press { return Break(Next); }
            self.cancel.repeat = true;
            self.pointer.cancel(term);
            if tabs.active_tab_mut().swap_active(direction, turn.area) {
                tabs.resize_terminals_to_rects(turn.cell_w, turn.cell_h);
                tabs.active_tab_mut().mark_all_dirty();
                self.redraw = true;
            }
            return Break(Restart);
        }
        let navigation = [
            (&keys.bindings.pane_left, NavDirection::Left),
            (&keys.bindings.pane_right, NavDirection::Right),
            (&keys.bindings.pane_up, NavDirection::Up),
            (&keys.bindings.pane_down, NavDirection::Down),
        ];
        let direction = navigation.into_iter().find(|(keys, _)| raw.matches_binding(keys));
        if direction.is_some() || (has_split && raw.matches_binding(&keys.bindings.toggle_last_pane)) {
            let moved = match direction {
                Some((_, dir)) => tabs.active_tab_mut().navigate(dir, turn.area),
                None if raw.action == KeyAction::Press => {
                    self.cancel.repeat = true;
                    tabs.active_tab_mut().toggle_last_pane(turn.area)
                }
                None => return Break(Next),
            };
            if moved {
                if tabs.is_zoomed() { tabs.resize_terminals_to_rects(turn.cell_w, turn.cell_h); }
                redraw_for_focus_change(tabs.active_tab_mut());
                self.redraw = true;
            }
            return Break(Restart);
        }
        let resize = [
            (&keys.bindings.resize_left, -0.05, Direction::Horizontal),
            (&keys.bindings.resize_right, 0.05, Direction::Horizontal),
            (&keys.bindings.resize_up, -0.05, Direction::Vertical),
            (&keys.bindings.resize_down, 0.05, Direction::Vertical),
        ];
        let adjustment = resize.into_iter().find(|(keys, ..)| raw.matches_binding(keys));
        let equalize = has_split && raw.matches_binding(&keys.bindings.equalize_splits);
        if adjustment.is_some() || equalize || (has_split && raw.matches_binding(&keys.bindings.toggle_split_orientation)) {
            let changed = match adjustment {
                Some((_, delta, direction)) => tabs.active_tab_mut()
                    .resize_active(delta, direction, turn.area, turn.cell_w, turn.cell_h),
                None if raw.action == KeyAction::Press => {
                    self.cancel.repeat = true;
                    let tab = tabs.active_tab_mut();
                    if equalize {
                        tab.equalize(turn.area, turn.cell_w, turn.cell_h)
                    } else {
                        tab.toggle_split_orientation(turn.area, turn.cell_w, turn.cell_h)
                    }
                }
                None => return Break(Next),
            };
            if changed {
                tabs.resize_terminals_to_rects(turn.cell_w, turn.cell_h);
                tabs.active_tab_mut().mark_all_dirty();
                self.redraw = true;
            }
            return Break(Restart);
        }
        if raw.matches_binding(&keys.bindings.zoom_pane) {
            if raw.action == KeyAction::Repeat { return Break(Next); }
            if !tabs.active_tab_mut().toggle_zoom() { return Break(Restart); }
            tabs.relayout_active(turn.area);
            if tabs.is_zoomed() {
                let cols = (turn.area.width / turn.cell_w).floor() as usize;
                let rows = (turn.area.height / turn.cell_h).floor() as usize;
                let t = tabs.active_terminal_mut();
                t.resize(cols.max(1), rows.max(1));
            } else {
                tabs.resize_terminals_to_rects(turn.cell_w, turn.cell_h);
            }
            tabs.active_tab_mut().mark_all_dirty();
            self.redraw = true;
            return Break(Restart);
        }
        let join = if can_join && raw.matches_binding(&keys.bindings.join_tab_right) {
            Some(Direction::Horizontal)
        } else if can_join && raw.matches_binding(&keys.bindings.join_tab_down) {
            Some(Direction::Vertical)
        } else {
            None
        };
        if join.is_some() || (has_split && raw.matches_binding(&keys.bindings.detach_pane)) {
            if raw.action != KeyAction::Press { return Break(Next); }
            self.cancel.repeat = true;
            let mut area = turn.area;
            let moved = if let Some(direction) = join {
                if tabs.tab_count() == 2 { area.height += turn.cell_h + 6.0; }
                tabs.join_tab(direction, area, turn.cell_w, turn.cell_h, turn.is_root)
            } else {
                if tabs.tab_count() == 1 { area.height -= turn.cell_h + 6.0; }
                tabs.detach_pane(area, turn.cell_w, turn.cell_h)
            };
            if moved {
                self.pointer.cancel(tabs.active_terminal());
                self.cancel.gesture = true;
                self.redraw = true;
            }
            return Break(Restart);
        }
        Continue(())
    }

    /// Open, close, arrange and choose tabs.
    fn tab_key(&mut self, raw: &RawKeyEvent, keys: &Keys, tabs: &mut TabManager, turn: &Turn) -> Step {
        let tab_count = tabs.tab_count();
        let has_tabs = tab_count > 1;
        let term = tabs.active_terminal_mut();
        if raw.matches_binding(&keys.bindings.new_tab) {
            if raw.action == KeyAction::Repeat { return Break(Next); }
            let user = term.pane_user(turn.cfg.terminal.inherit_cwd);
            if turn.persistent_login && user.is_none() { return Break(Next); }
            let share = user.is_some() || !turn.is_root;
            let mut rect = turn.area;
            if !turn.tab_bar_visible { rect.height -= turn.cell_h + 6.0; }
            let size = ((rect.width / turn.cell_w).floor().max(1.) as usize,
                        (rect.height / turn.cell_h).floor().max(1.) as usize);
            let new_term = Terminal::spawn(size, (turn.cell_w as u32, turn.cell_h as u32),
                turn.cfg.terminal.scrollback_lines, &turn.cfg.terminal.term_env, turn.extra_env, user);
            if let Ok(mut new_term) = new_term.inspect_err(|e| warn!("Cannot open tab: {e:#}")) {
                if share {
                    new_term.clipboard = tabs.active_terminal().clipboard.clone();
                }
                configure_terminal(&mut new_term, turn.cfg, turn.cell_w, turn.cell_h);
                tabs.new_tab(new_term, turn.area);
            }
            self.redraw = true;
            return Break(Restart);
        }
        if raw.matches_binding(&keys.bindings.close_tab) {
            if raw.action != KeyAction::Press { return Break(Next); }
            let tab = tabs.active_tab();
            if turn.cfg.terminal.confirm_close_tab && tabs.tabs.len() > 1 && tab.panes.len() > 1 {
                let confirmed = self.pending_close.take().is_some_and(|c| {
                    self.toasts.retain(|t| t.show_until != c.deadline);
                    c.released && c.deadline > Instant::now() && c.key == raw.keycode
                });
                if !confirmed {
                    let deadline = Instant::now() + Duration::from_secs(4);
                    self.pending_close = Some(PendingClose {
                        active: turn.pane, panes: tab.panes.keys().copied().collect(),
                        deadline, key: raw.keycode, released: false,
                    });
                    self.toasts.push(overlay::Toast {
                        live: None,
                        owner: if turn.is_root { tabs.active_terminal().logged_in_uid() } else { None },
                        title: format!("Close {} panes?", tab.panes.len()),
                        body: "Repeat to close, Esc cancels".into(),
                        urgency: 2, show_until: deadline,
                    });
                    self.redraw = true;
                    return Break(Restart);
                }
            }
            if !tabs.close_active_tab() {
                if !tabs.close_active_pane(turn.area) {
                    if turn.persistent_login {
                        self.close_login = true;
                        return Break(Restart);
                    }
                    info!("Last tab closed, exiting");
                    return Break(Exit);
                }
                // The remaining panes grew into the closed one's space.
                tabs.resize_terminals_to_rects(turn.cell_w, turn.cell_h);
            }
            // Mark all panes dirty so FBO is fully re-rendered with new active tab
            tabs.active_tab_mut().mark_all_dirty();
            self.redraw = true;
            return Break(Restart);
        }
        let left = has_tabs && raw.matches_binding(&keys.bindings.move_tab_left);
        if left || (has_tabs && raw.matches_binding(&keys.bindings.move_tab_right)) {
            let index = tabs.active_tab;
            let target = if left { index.saturating_sub(1) } else { index + 1 };
            self.redraw |= tabs.move_active_tab(target);
            return Break(Restart);
        }
        if raw.matches_binding(&keys.bindings.toggle_last_tab) {
            if raw.action != KeyAction::Press { return Break(Next); }
            self.redraw |= tabs.toggle_last_tab();
            return Break(Restart);
        }
        // Without that tab the application receives the key.
        if let Some(index) = raw.binding_index(&keys.bindings.select_tab)
            .filter(|&index| has_tabs && index < tab_count)
        {
            self.redraw |= tabs.select_tab(index);
            return Break(Restart);
        }
        if raw.matches_binding(&keys.bindings.rename_tab) {
            if raw.action == KeyAction::Press {
                let name = tabs.active_tab().name.clone().unwrap_or_default();
                tabs.active_terminal_mut().start_naming(&name);
                self.redraw = true;
                return Break(Stop);
            }
            return Break(Next);
        }
        if raw.matches_binding(&keys.bindings.next_tab) {
            self.redraw |= tabs.next_tab(raw.action == KeyAction::Press);
            return Break(Restart);
        }
        if raw.matches_binding(&keys.bindings.prev_tab) {
            self.redraw |= tabs.prev_tab(raw.action == KeyAction::Press);
            return Break(Restart);
        }
        Continue(())
    }

    /// Keys while the cursor of copy mode is shown
    fn copy_mode_key(&mut self, raw: &RawKeyEvent, term: &mut Terminal) -> Step {
        let before = (term.copy_mode, term.selection, term.scroll_offset);
        if let Some((forward, till)) = term.copy_mode.and_then(|cm| cm.pending_find) {
            if raw.action == KeyAction::Repeat || input::is_modifier_keysym(raw.keysym) { return Break(Next); }
            match raw.utf8.chars().next().filter(|ch| !ch.is_control()) {
                Some(ch) => term.copy_mode_find(terminal::CopyFind { ch, forward, till }, false),
                // Any other key gives up the search.
                None => term.copy_mode.as_mut().unwrap().pending_find = None,
            }
            self.redraw = true;
            return Break(Next);
        }
        match raw.keysym {
            // Escape: Exit copy mode
            keysyms::KEY_Escape => {
                term.exit_copy_mode();
            }
            // h / Left arrow: Move left
            keysyms::KEY_h | keysyms::KEY_Left => {
                term.copy_mode_glyph(false);
            }
            // j / Down arrow: Move down
            keysyms::KEY_j | keysyms::KEY_Down => {
                term.copy_mode_move(1, 0);
            }
            // k / Up arrow: Move up
            keysyms::KEY_k | keysyms::KEY_Up => {
                term.copy_mode_move(-1, 0);
            }
            // l / Right arrow: Move right
            keysyms::KEY_l | keysyms::KEY_Right => {
                term.copy_mode_glyph(true);
            }
            // f, F, t, T: Find a character in the line, then ; and ,
            key @ (keysyms::KEY_f | keysyms::KEY_F
                | keysyms::KEY_t | keysyms::KEY_T)
                if !raw.mods_ctrl && !raw.mods_alt && !raw.mods_super =>
            {
                let letter = key as u8;
                if let Some(cm) = &mut term.copy_mode {
                    cm.pending_find = Some((letter.is_ascii_lowercase(), letter.eq_ignore_ascii_case(&b't')));
                }
            }
            keysyms::KEY_semicolon => term.copy_mode_find_again(false),
            keysyms::KEY_comma => term.copy_mode_find_again(true),
            // v: Toggle selection, V: of lines, Ctrl+v: of a rectangle
            keysyms::KEY_V if !raw.mods_ctrl => term.copy_mode_toggle_lines(),
            keysyms::KEY_v | keysyms::KEY_V => {
                term.copy_mode_toggle_selection(raw.mods_ctrl);
            }
            // y: Yank (copy and exit)
            keysyms::KEY_y => {
                term.copy_mode_yank();
            }
            // g: Go to top
            keysyms::KEY_g => {
                term.copy_mode_goto_top();
            }
            // G: Go to bottom
            keysyms::KEY_G => {
                term.copy_mode_goto_bottom();
            }
            // 0 / Home: Line start
            keysyms::KEY_0 | keysyms::KEY_Home => {
                term.copy_mode_goto_line_start();
            }
            // $ / End: Line end
            keysyms::KEY_dollar | keysyms::KEY_End => {
                term.copy_mode_goto_line_end();
            }
            keysyms::KEY_percent if !raw.mods_ctrl && !raw.mods_alt && !raw.mods_super => {
                term.copy_mode_matching_bracket();
            }
            // w: Word forward
            keysyms::KEY_w => {
                term.copy_mode_word(true);
            }
            // b: Word backward
            keysyms::KEY_b => {
                term.copy_mode_word(false);
            }
            // Ctrl+u: Half page up
            keysyms::KEY_u if raw.mods_ctrl => {
                term.copy_mode_page_up();
            }
            // Ctrl+d: Half page down
            keysyms::KEY_d if raw.mods_ctrl => {
                term.copy_mode_page_down();
            }
            // /: Enter search mode
            keysyms::KEY_slash => {
                term.start_search();
                self.redraw = true;
                return Break(Stop);
            }
            _ => {}
        }
        self.redraw |= before != (term.copy_mode, term.selection, term.scroll_offset);
        Break(Next)
    }

    /// Open the search bar and type into it.
    fn search_bar_key(&mut self, raw: &RawKeyEvent, keys: &Keys, tabs: &mut TabManager, turn: &Turn) -> Step {
        let term = tabs.active_terminal_mut();
        // Search mode start (configurable)
        if raw.matches_binding(&keys.bindings.search) {
            if raw.action == KeyAction::Repeat { return Break(Next); }
            if term.search.is_none() {
                term.start_search();
                info!("Search mode started");
                self.redraw = true;
                return Break(Stop);
            }
            return Break(Next);
        }

        if term.search.is_some() {
            if raw.action == KeyAction::Repeat && self.search_keys.get(&raw.keycode) != Some(&turn.ime_target) {
                return Break(Next);
            }
            if let Some(client) = turn.ime {
                if !client.send_key(raw) {
                    return Break(Retry);
                }
            } else {
                search_key(term, raw.keysym, &raw.utf8, raw.mods_ctrl, raw.mods_shift);
            }
            self.search_keys.insert(raw.keycode, turn.ime_target);
            self.redraw = true;
            if term.search.is_none() { return Break(Stop); }
            return Break(Next);
        }
        Continue(())
    }

    /// Font size, labels for links and selecting text
    fn view_key(&mut self, raw: &RawKeyEvent, keys: &Keys, tabs: &mut TabManager, turn: &Turn) -> Step {
        let term = tabs.active_terminal_mut();
        // Font size change (increase / decrease / reset)
        let font_size_change = if raw.matches_binding(&keys.bindings.font_increase) {
            Some(turn.font_size_delta + 2)
        } else if raw.matches_binding(&keys.bindings.font_decrease) {
            Some(turn.font_size_delta - 2)
        } else if raw.matches_binding(&keys.bindings.font_reset) {
            Some(0)
        } else {
            None
        };
        if let Some(new_delta) = font_size_change {
            return Break(FontSize(new_delta));
        }

        if raw.matches_binding(&keys.bindings.hints) {
            if raw.action == KeyAction::Repeat { return Break(Next); }
            if let Some(hints) = hints::Hints::new(term.visible_targets()) {
                self.pointer.cancel(term);
                self.cancel.gesture = true;
                self.url_menu = Some(HintPicker { owner: turn.pane, hints });
                self.redraw = true;
            }
            return Break(Next);
        }

        // Text selection keybinds (configurable, default: Shift+Arrow/Home/End).
        // Full-screen apps (Neovim, Emacs, less, ...) run on the
        // alternate screen and use these keys for their own selection,
        // so pass them through there; copy mode still works.
        let selection_move = if term.grid.is_alternate_screen() {
            None
        } else {
            [
                (&keys.bindings.select_left, SelectionMove::Left),
                (&keys.bindings.select_right, SelectionMove::Right),
                (&keys.bindings.select_up, SelectionMove::Up),
                (&keys.bindings.select_down, SelectionMove::Down),
                (&keys.bindings.select_home, SelectionMove::Home),
                (&keys.bindings.select_end, SelectionMove::End),
            ]
            .into_iter()
            .find(|(kb, _)| raw.matches_binding(kb))
            .map(|(_, movement)| movement)
        };

        if let Some(movement) = selection_move {
            self.redraw |= handle_selection_key(term, movement);
            return Break(Next);
        }
        Continue(())
    }

    /// Everything else belongs to the application.
    fn send_key(&mut self, raw: &RawKeyEvent, tabs: &mut TabManager, turn: &Turn) -> Step {
        let term = tabs.active_terminal_mut();
        // DECARM controls keys sent to this application. Local shortcuts
        // and the release belonging to the original press still work.
        if !term.grid.modes.auto_repeat {
            self.cancel.key = Some(raw.keycode);
            if raw.action == KeyAction::Repeat { return Break(Next); }
        }

        // Clear selection on non-modified key input. A modifier
        // pressed alone (e.g. Ctrl before Shift when typing the copy
        // chord) is not input and must keep the selection.
        if term.selection.is_some() && !raw.mods_shift && !input::is_modifier_keysym(raw.keysym) {
            term.clear_selection();
            self.echo_wait_until.get_or_insert_with(|| Instant::now() + Duration::from_millis(ECHO_GRACE_MS));
        }

        if raw.action == KeyAction::Repeat
            && self.key_owners.get(&raw.keycode) != Some(&turn.pane) {
            return Break(Next);
        }
        let previous_offset = term.scroll_offset;
        if raw.action == KeyAction::Press && !input::is_modifier_keysym(raw.keysym) {
            latency::key(raw.time_usec);
        }
        if !dispatch_key(term, turn.ime, raw) {
            return Break(Retry);
        }
        if previous_offset != term.scroll_offset {
            self.echo_wait_until.get_or_insert_with(|| Instant::now() + Duration::from_millis(ECHO_GRACE_MS));
        }
        self.key_owners.insert(raw.keycode, turn.pane);
        self.modifier_used = false;
        Break(Next)
    }
}

pub fn write_raw_key(term: &mut terminal::Terminal, raw: &input::evdev::RawKeyEvent) {
    match raw.action {
        input::KeyAction::Press => term.grid.keyboard.note_press(raw.keycode),
        input::KeyAction::Release if !term.grid.keyboard.take_release(raw.keycode) => return,
        input::KeyAction::Repeat if !term.allows_repeat() => return,
        _ => {}
    }
    write_key(term, raw.keypad.unwrap_or(raw.keysym), &raw.utf8, raw.mods_ctrl,
        raw.mods_alt, raw.mods_shift, raw.action, raw.alternate, raw.mods_super,
        raw.num_lock, raw.locks);
    if raw.action != input::KeyAction::Release { term.note_key(raw.action == input::KeyAction::Repeat); }
}

pub fn write_key(
    term: &mut terminal::Terminal,
    keysym: u32,
    utf8: &str,
    ctrl: bool,
    alt: bool,
    shift: bool,
    action: input::KeyAction,
    alternate: Option<input::evdev::AlternateKeys>,
    mods_super: bool,
    num_lock: bool,
    locks: u8,
) {
    let config = input::KeyboardConfig {
        application_keypad: term.grid.modes.application_keypad && !num_lock,
        mods_super,
        locks,
        application_cursor_keys: term.grid.modes.application_cursor_keys,
        delete_sends_del: term.grid.modes.delete_sends_del,
        backarrow_sends_bs: term.grid.modes.backarrow_sends_bs,
        linefeed_newline: term.grid.modes.linefeed_newline,
        modify_other_keys: term.grid.keyboard.modify_other_keys,
        kitty_flags: term.grid.keyboard.kitty_flags,
        key_action: action,
        alternate,
    };
    let bytes = input::keysym_to_bytes_with_mods(
        xkbcommon::xkb::Keysym::new(keysym),
        utf8,
        ctrl,
        alt,
        shift,
        &config,
    );
    if !bytes.is_empty() {
        if action != input::KeyAction::Release && !input::is_modifier_keysym(keysym) {
            term.follow_input();
        }
        if term.write_to_pty(&bytes).is_ok() && action != input::KeyAction::Release {
            latency::sent();
        }
    }
}

pub fn search_key(term: &mut terminal::Terminal, keysym: u32, utf8: &str, ctrl: bool, shift: bool) {
    if let Some(ref mut search) = term.search {
        let submitted = search.submitted;

        match keysym {
            xkbcommon::xkb::keysyms::KEY_Return | xkbcommon::xkb::keysyms::KEY_KP_Enter if search.naming => {
                term.tab_name = term.search.take().map(|search| search.query);
            }
            xkbcommon::xkb::keysyms::KEY_u | xkbcommon::xkb::keysyms::KEY_U if ctrl && search.naming => search.query.clear(),
            xkbcommon::xkb::keysyms::KEY_BackSpace if search.naming => { search.query.pop(); }
            _ if search.naming && (ctrl || keysym != xkbcommon::xkb::keysyms::KEY_Escape) => {
                if !ctrl { term.append_search_text(utf8); }
            }
            // Escape: End search
            xkbcommon::xkb::keysyms::KEY_Escape => {
                term.end_search();
                info!("Search mode ended");
            }
            // Enter: Execute search
            xkbcommon::xkb::keysyms::KEY_Return
            | xkbcommon::xkb::keysyms::KEY_KP_Enter => {
                term.submit_search();
            }
            xkbcommon::xkb::keysyms::KEY_Up => term.recall_search(true),
            xkbcommon::xkb::keysyms::KEY_Down => term.recall_search(false),
            xkbcommon::xkb::keysyms::KEY_i | xkbcommon::xkb::keysyms::KEY_I if ctrl => {
                search.ignore_case = !search.ignore_case;
                search.clear_matches();
            }
            xkbcommon::xkb::keysyms::KEY_r | xkbcommon::xkb::keysyms::KEY_R if ctrl => {
                search.regex = !search.regex;
                search.clear_matches();
            }
            xkbcommon::xkb::keysyms::KEY_w | xkbcommon::xkb::keysyms::KEY_W if ctrl => {
                search.whole_word = !search.whole_word;
                search.clear_matches();
            }
            // Backspace: Delete one character
            xkbcommon::xkb::keysyms::KEY_BackSpace => {
                search.query.pop();
                // Clear matches when query changes
                search.clear_matches();
            }
            // n / N: Move between matches (only after search executed)
            xkbcommon::xkb::keysyms::KEY_n | xkbcommon::xkb::keysyms::KEY_N
                if submitted =>
            {
                term.navigate_search(shift);
            }
            // Normal character: Add to query
            _ => {
                if !utf8.is_empty() && !ctrl {
                    term.append_search_text(utf8);
                }
            }
        }
    }
}

pub fn dispatch_key(
    term: &mut terminal::Terminal,
    ime: Option<&input::ime::ImeClient>,
    raw: &input::evdev::RawKeyEvent,
) -> bool {
    // Only physical input dispatched to this pane can authorize an OSC 52 reply.
    // Forward Ctrl+V normally so programs with their own binding still receive it.
    let paste_key = raw.action != input::KeyAction::Release && raw.mods_ctrl
        && !raw.mods_alt && !raw.mods_shift
        && matches!(raw.keysym, xkbcommon::xkb::keysyms::KEY_v | xkbcommon::xkb::keysyms::KEY_V);
    if let Some(ime) = ime {
        if !ime.send_key(raw) { return false; }
    } else {
        write_raw_key(term, raw);
    }
    if paste_key { term.note_paste_key(); }
    true
}

/// Direction for a configurable text-selection keybind.
pub enum SelectionMove {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

/// Update text selection range for a configured selection keybind.
/// Returns whether the highlight changed.
pub fn handle_selection_key(term: &mut terminal::Terminal, movement: SelectionMove) -> bool {
    let previous = term.selection;
    let cols = term.grid.cols();
    let rows = term.grid.rows();
    let cur_row = term.grid.cursor_row.saturating_add(term.scroll_offset).min(rows - 1);
    let cur_col = term.grid.cursor_col.min(cols - 1);

    // Start selection with cursor position as anchor if no selection exists
    let sel = term.selection.get_or_insert(terminal::Selection {
        anchor_row: cur_row,
        anchor_col: cur_col,
        end_row: cur_row,
        end_col: cur_col,
        block: false,
    });

    match movement {
        SelectionMove::Left => {
            if sel.end_col > 0 {
                sel.end_col -= 1;
            } else if sel.end_row > 0 && !sel.block {
                sel.end_row -= 1;
                sel.end_col = cols.saturating_sub(1);
            }
        }
        SelectionMove::Right => {
            if sel.end_col < cols - 1 {
                sel.end_col += 1;
            } else if sel.end_row < rows - 1 && !sel.block {
                sel.end_row += 1;
                sel.end_col = 0;
            }
        }
        SelectionMove::Up => {
            sel.end_row = sel.end_row.saturating_sub(1);
        }
        SelectionMove::Down => {
            sel.end_row = (sel.end_row + 1).min(rows - 1);
        }
        SelectionMove::Home => {
            sel.end_col = 0;
        }
        SelectionMove::End => {
            sel.end_col = cols.saturating_sub(1);
        }
    }
    // At the edge of the view the selection may continue off screen.
    let moved = term.selection != previous;
    if moved { term.selection_end_moved(); }
    moved
}

/// Return whether navigation changed the highlighted item.
pub fn move_in_list(index: &mut usize, count: usize, steps: isize) -> bool {
    let next = index.saturating_add_signed(steps).min(count.saturating_sub(1));
    let changed = next != *index;
    *index = next;
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_endpoints_do_not_request_a_frame() {
        let mut row = 0;
        assert!(!move_in_list(&mut row, 0, 1));
        assert!(!move_in_list(&mut row, 3, -1));
        assert!(move_in_list(&mut row, 3, 10));
        assert_eq!(row, 2);
        assert!(!move_in_list(&mut row, 3, 1));
        assert!(move_in_list(&mut row, 3, -10));
        assert_eq!(row, 0);
    }

    #[test]
    fn tab_names_are_edited_in_the_search_bar() {
        use xkbcommon::xkb::keysyms;
        let mut term = terminal::Terminal::for_test(20, 3);
        term.start_naming("old");
        search_key(&mut term, keysyms::KEY_BackSpace, "", false, false);
        search_key(&mut term, keysyms::KEY_n, "n", false, false);
        // Search shortcuts do nothing here.
        for key in [keysyms::KEY_r, keysyms::KEY_i, keysyms::KEY_w] { search_key(&mut term, key, "", true, false); }
        for key in [keysyms::KEY_Up, keysyms::KEY_Down] { search_key(&mut term, key, "", false, false); }
        assert_eq!(term.search.as_ref().unwrap().query, "oln");
        search_key(&mut term, keysyms::KEY_U, "", true, false);
        term.append_search_text("作業");
        search_key(&mut term, keysyms::KEY_Return, "\r", false, false);
        assert!(term.search.is_none());
        assert_eq!(term.tab_name.take().as_deref(), Some("作業"));
        term.start_naming("作業");
        search_key(&mut term, keysyms::KEY_Escape, "\x1b", false, false);
        assert!(term.search.is_none() && term.tab_name.is_none());
    }

    #[test]
    fn selection_keys_keep_text_outside_the_view() {
        let mut term = terminal::Terminal::test_with_scrollback(5, 2, 10);
        for line in ["one", "two", "three", "four"] {
            for ch in line.chars() { term.grid.put_char(ch); }
            if line != "four" { term.grid.carriage_return(); term.grid.linefeed(); }
        }
        term.scroll_back(1);
        term.selection = Some(terminal::Selection { anchor_row: 0, anchor_col: 0, end_row: 1, end_col: 4, block: false });
        term.scroll_back(1);
        assert_eq!(term.get_selection_text(), "two\nthree");
        // The highlight already reaches the last visible cell.
        assert!(!handle_selection_key(&mut term, SelectionMove::End));
        assert_eq!(term.get_selection_text(), "two\nthree");
        assert!(handle_selection_key(&mut term, SelectionMove::Up));
        // The end is now the last cell of the first row, before the anchor.
        assert_eq!(term.get_selection_text(), "\nt");
    }

    #[test]
    fn selection_keys_use_visible_columns() {
        let mut term = terminal::Terminal::for_test(6, 5);
        term.scroll_offset = 2;
        handle_selection_key(&mut term, SelectionMove::End);
        let sel = term.selection.unwrap();
        assert_eq!((sel.anchor_row, sel.end_col), (2, 5));
    }
}
