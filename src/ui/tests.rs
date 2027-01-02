//! Operations from the event to what the user sees and the application gets.

use super::*;
use crate::input::{evdev::RawKeyEvent, ScrollAxis};
use crate::pane::Direction;
use std::io::{Read, Seek};

const CELL: (f32, f32) = (10.0, 20.0);
const SCREEN: (f32, f32) = (600.0, 400.0);

/// bcon without a screen. Panes write to files instead of shells.
struct Desk {
    cfg: config::Config,
    shortcuts: Bindings,
    tables: Vec<KeyTable>,
    tabs: TabManager,
    ui: Ui,
    written: Vec<std::fs::File>,
    time: u64,
}

/// A US key by its evdev code
fn key(code: u32, keysym: u32, text: &str) -> RawKeyEvent {
    RawKeyEvent {
        keypad: None, num_lock: false, mods_super: false, repeat_chord_changed: false, alternate: None,
        keysym, keycode: code, xkb_state: 0, locks: 0, utf8: text.into(), is_press: true, time_usec: 0,
        action: KeyAction::Press, mods_ctrl: false, mods_shift: false, mods_alt: false,
    }
}

/// The same with Ctrl and Shift, as in most shortcuts
fn chord(letter: char) -> RawKeyEvent {
    let code = match letter {
        'O' => 24, 'P' => 25, 'Q' => 16, 'V' => 47, _ => unreachable!(),
    };
    RawKeyEvent { mods_ctrl: true, mods_shift: true, ..key(code, letter as u32, "") }
}

fn release(key: &RawKeyEvent) -> RawKeyEvent {
    RawKeyEvent { is_press: false, action: KeyAction::Release, ..key.clone() }
}

const ESCAPE: (u32, u32, &str) = (1, keysyms::KEY_Escape, "\x1b");

impl Desk {
    fn new(text: &str) -> Self {
        let cfg = config::Config::default();
        let (term, sink) = Terminal::test_with_sink(58, 19);
        let mut desk = Self {
            shortcuts: Bindings::new(&cfg.keybinds), tables: KeyTable::load(&cfg), cfg,
            tabs: TabManager::new(term, Self::area()), ui: Ui::new((300, 200)), written: vec![sink], time: 0,
        };
        desk.print(text);
        desk.ui.redraw = false;
        desk
    }

    fn area() -> PaneRect { PaneRect::new(10.0, 10.0, SCREEN.0 - 20.0, SCREEN.1 - 20.0) }

    fn print(&mut self, text: &str) { self.term().process_output(text.as_bytes()); }

    fn term(&mut self) -> &mut Terminal { self.tabs.active_terminal_mut() }

    /// A new pane to the right, which becomes the active one
    fn split(&mut self) -> PaneId {
        let (mut term, sink) = Terminal::test_with_sink(28, 19);
        term.clipboard = self.term().clipboard.clone();
        self.written.push(sink);
        self.tabs.split(Direction::Horizontal, term, Self::area());
        self.tabs.resize_terminals_to_rects(CELL.0, CELL.1);
        self.tabs.active_pane_id()
    }

    /// What the program in this pane received
    fn sent(&mut self, pane: usize) -> String {
        let mut text = String::new();
        self.written[pane].rewind().unwrap();
        self.written[pane].read_to_string(&mut text).unwrap();
        text
    }

    fn event(&mut self, mut event: InputEvent) -> Flow {
        let tiles = if self.tabs.active_tab().pane_count() > 1 { self.tabs.active_tab().layout.tiles.clone() } else { Vec::new() };
        let rect = self.tabs.active_tab().active_pane().rect;
        let pane = self.tabs.active_pane_id();
        let display = drm::DisplayConfig {
            connector_handle: ::drm::control::from_u32(1).unwrap(), crtc_handle: ::drm::control::from_u32(1).unwrap(),
            mode: drm_ffi::drm_mode_modeinfo::default().into(), width: SCREEN.0 as u32, height: SCREEN.1 as u32, rotation: 0,
        };
        let turn = Turn {
            cfg: &self.cfg, shortcuts: &self.shortcuts, tables: &self.tables, pane,
            ime_target: (pane, self.tabs.active_terminal().search_generation()), ime: None,
            cell_w: CELL.0, cell_h: CELL.1, screen_w: SCREEN.0, area: Self::area(),
            mouse_offset: if tiles.is_empty() { (10.0, 10.0) } else { (rect.x.into(), rect.y.into()) }, tiles: &tiles,
            tab_bar: &Default::default(), tab_bar_y: SCREEN.1 - 26.0, tab_bar_visible: self.tabs.tab_count() > 1,
            panel: &overlay::Panel { width: 250.0, height: SCREEN.1, header: 36.0, footer: 28.0, item: 44.0, rows: 7 },
            display: &display, pointer_present: true, pointer_at: (self.ui.mouse_x, self.ui.mouse_y),
            font_size_delta: 0, is_root: false, persistent_login: false, extra_env: &[],
        };
        match self.ui.prepare(&mut event, &mut self.tabs, &turn) {
            Break(flow) => flow,
            Continue(keys) => self.ui.handle(&event, false, &keys, &mut self.tabs, &turn).break_value().unwrap_or(Next),
        }
    }

    fn press(&mut self, key: &RawKeyEvent) -> Flow { self.event(InputEvent::Key(key.clone())) }

    fn tap(&mut self, key: &RawKeyEvent) -> Flow {
        let flow = self.press(key);
        self.event(InputEvent::Key(release(key)));
        flow
    }

    fn escape(&mut self) { self.tap(&key(ESCAPE.0, ESCAPE.1, ESCAPE.2)); }

    fn move_to(&mut self, x: f64, y: f64) { self.event(InputEvent::Mouse(MouseEvent::Move { x, y })); }

    fn button(&mut self, button: MouseButton, down: bool) -> Flow {
        let (x, y) = (self.ui.mouse_x, self.ui.mouse_y);
        self.time += 50_000;
        self.event(InputEvent::Mouse(if down {
            MouseEvent::ButtonPress { button, x, y, stream: 1, time: self.time }
        } else {
            MouseEvent::ButtonRelease { button, x, y }
        }))
    }

    fn click(&mut self) -> Flow {
        let flow = self.button(MouseButton::Left, true);
        self.button(MouseButton::Left, false);
        flow
    }

    fn wheel(&mut self, notches: f64) {
        let (x, y) = (self.ui.mouse_x, self.ui.mouse_y);
        self.event(InputEvent::Mouse(MouseEvent::Scroll {
            axis: ScrollAxis::Vertical, finger: false, lines: notches * 3.0, notches, release: None,
            x, y, stream: 2, at: Instant::now(),
        }));
    }

    fn clipboard(&mut self) -> String { self.term().clipboard.read().unwrap() }
}

#[test]
fn typing_goes_to_the_pane_and_hides_the_pointer() {
    let mut desk = Desk::new("$ ");
    desk.cfg.mouse.hide_when_typing = true;
    desk.tap(&key(30, 'a' as u32, "a"));
    assert_eq!(desk.sent(0), "a");
    assert!(desk.ui.mouse_hidden && desk.ui.key_owners.is_empty());
    desk.move_to(50.0, 50.0);
    assert!(!desk.ui.mouse_hidden);
}

#[test]
fn a_release_reaches_the_pane_that_got_the_press() {
    let mut desk = Desk::new("\x1b[>10u");
    let a = key(30, 'a' as u32, "a");
    desk.press(&a);
    let before = desk.sent(0);
    desk.split();
    desk.event(InputEvent::Key(release(&a)));
    assert!(desk.sent(0).len() > before.len());
    assert_eq!(desk.sent(1), "");
}

#[test]
fn pasting_several_lines_asks_once() {
    let mut desk = Desk::new("$ ");
    desk.cfg.terminal.confirm_multiline_paste = true;
    desk.term().clipboard.set("one\ntwo".into()).unwrap();
    desk.tap(&chord('V'));
    assert!(desk.ui.pending_paste.is_some() && desk.ui.toasts.len() == 1 && desk.sent(0).is_empty());
    desk.escape();
    assert!(desk.ui.pending_paste.is_none() && desk.ui.toasts.is_empty() && desk.sent(0).is_empty());
    desk.tap(&chord('V'));
    desk.tap(&chord('V'));
    assert!(desk.ui.pending_paste.is_none() && desk.ui.toasts.is_empty());
    assert_eq!(desk.sent(0), "one\rtwo");
}

#[test]
fn closing_a_tab_with_panes_needs_a_second_press() {
    let mut desk = Desk::new("");
    desk.tabs.new_tab(Terminal::for_test(58, 19), Desk::area());
    desk.split();
    // Holding the key is not a second press.
    let mut close = chord('Q');
    desk.press(&close);
    desk.press(&close);
    assert_eq!(desk.tabs.tab_count(), 2);
    desk.escape();
    assert!(desk.ui.pending_close.is_none() && desk.ui.toasts.is_empty());
    desk.tap(&close);
    assert!(matches!(desk.press(&close), Restart));
    assert_eq!(desk.tabs.tab_count(), 1);
    // The last one ends bcon.
    close = release(&close);
    desk.event(InputEvent::Key(close));
    assert!(matches!(desk.press(&chord('Q')), Exit));
}

#[test]
fn the_prefix_opens_a_table_for_one_action() {
    let mut desk = Desk::new("");
    let (left, right) = (desk.tabs.active_pane_id(), desk.split());
    let first = |desk: &Desk| desk.tabs.active_tab().layout.tiles.iter().min_by(|a, b| a.1.x.total_cmp(&b.1.x)).unwrap().0;
    assert_eq!(first(&desk), left);
    desk.tap(&chord('P'));
    assert!(desk.ui.key_mode.is_some());
    desk.tap(&key(105, keysyms::KEY_Left, ""));
    assert_eq!(first(&desk), right);
    desk.tap(&key(30, 'a' as u32, "a"));
    assert!(desk.ui.key_mode.is_none());
    // A key that the table does not have only closes it.
    desk.tap(&chord('P'));
    desk.tap(&key(16, 'q' as u32, "q"));
    assert!(desk.ui.key_mode.is_none());
    assert_eq!(desk.sent(1), "a");
}

#[test]
fn clicks_select_and_copy() {
    let mut desk = Desk::new("one two three\r\n");
    desk.move_to(65.0, 15.0);
    desk.click();
    assert!(desk.term().selection.is_none());
    desk.click();
    assert_eq!(desk.clipboard(), "two");
    desk.click();
    assert_eq!(desk.clipboard(), "one two three");
    desk.time += 1_000_000;
    desk.move_to(11.0, 15.0);
    desk.button(MouseButton::Left, true);
    desk.move_to(75.0, 15.0);
    desk.button(MouseButton::Left, false);
    assert_eq!(desk.clipboard(), "one two");
    // Typing removes the selection.
    desk.tap(&key(30, 'a' as u32, "a"));
    assert!(desk.term().selection.is_none());
}

#[test]
fn applications_get_the_mouse_unless_shift_is_held() {
    let mut desk = Desk::new("text\x1b[?1000h\x1b[?1006h");
    desk.move_to(25.0, 15.0);
    desk.click();
    desk.wheel(-1.0);
    assert_eq!(desk.sent(0), "\x1b[<0;2;1M\x1b[<0;2;1m\x1b[<64;2;1M");
    let mut shift = key(42, keysyms::KEY_Shift_L, "");
    shift.mods_shift = true;
    desk.press(&shift);
    desk.click();
    desk.click();
    assert_eq!(desk.clipboard(), "text");
    assert_eq!(desk.sent(0), "\x1b[<0;2;1M\x1b[<0;2;1m\x1b[<64;2;1M");
}

#[test]
fn the_wheel_moves_the_pane_below_the_pointer() {
    let mut desk = Desk::new(&"line\r\n".repeat(60));
    let left = desk.tabs.active_pane_id();
    let right = desk.split();
    desk.move_to(30.0, 50.0);
    desk.wheel(-1.0);
    let panes = &desk.tabs.active_tab().panes;
    assert_eq!((panes[&left].terminal.scroll_offset, panes[&right].terminal.scroll_offset), (3, 0));
    // Only a click changes the focus.
    assert_eq!(desk.tabs.active_pane_id(), right);
    assert!(matches!(desk.button(MouseButton::Left, true), Restart));
    assert_eq!(desk.tabs.active_pane_id(), left);
}

#[test]
fn dragging_between_panes_resizes_them() {
    let mut desk = Desk::new("");
    let left = desk.tabs.active_pane_id();
    desk.split();
    let width = |desk: &Desk| desk.tabs.active_tab().panes[&left].rect.width;
    let before = width(&desk);
    desk.move_to(f64::from(10.0 + before) + 1.0, 100.0);
    desk.button(MouseButton::Left, true);
    desk.move_to(f64::from(10.0 + before) + 101.0, 100.0);
    assert_eq!(width(&desk), before);
    desk.button(MouseButton::Left, false);
    assert!((width(&desk) - before - 100.0).abs() < 11.0, "{before} {}", width(&desk));
}

#[test]
fn a_label_copies_its_link() {
    let mut desk = Desk::new("see https://a.example/x\r\n");
    desk.tap(&chord('O'));
    let menu = desk.ui.url_menu.as_ref().expect("labels");
    assert_eq!(menu.owner, desk.tabs.active_pane_id());
    // The mouse stays out of the application, and another key closes the labels.
    desk.wheel(-1.0);
    desk.tap(&key(28, keysyms::KEY_Return, "\r"));
    assert!(desk.ui.url_menu.is_none());
    desk.tap(&chord('O'));
    for (code, letter) in [(30, "a"), (31, "s"), (36, "j")] {
        if desk.ui.url_menu.is_some() { desk.tap(&key(code, letter.as_bytes()[0].into(), letter)); }
    }
    assert!(desk.ui.url_menu.is_none());
    assert_eq!(desk.clipboard(), "https://a.example/x");
    assert_eq!(desk.sent(0), "");
}

#[test]
fn font_keys_leave_the_size_to_the_main_loop() {
    let mut desk = Desk::new("");
    let mut plus = key(13, keysyms::KEY_plus, "");
    (plus.mods_ctrl, plus.mods_shift) = (true, true);
    assert!(matches!(desk.tap(&plus), FontSize(2)));
    assert!(matches!(desk.tap(&RawKeyEvent { mods_ctrl: true, ..key(12, keysyms::KEY_minus, "") }), FontSize(-2)));
    assert_eq!(desk.sent(0), "");
}
