//! What a key does in bcon, and sending it to an application.

use crate::{input, latency, terminal};
use log::info;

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
