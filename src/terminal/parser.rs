//! VT escape sequence parser
//!
//! Implements vte crate's Perform trait and applies parsed results to Grid.
//!
//! ## References
//! - ECMA-48: Control Functions for Coded Character Sets
//! - VT100/VT220: <https://vt100.net/docs/>
//! - Xterm Control Sequences: <https://invisible-island.net/xterm/ctlseqs/ctlseqs.html>
//! - Kitty Keyboard Protocol: <https://sw.kovidgoyal.net/kitty/keyboard-protocol/>

use std::sync::Arc;

use log::{debug, info, trace, warn};
use vte::{Params, Perform};

// ============================================================================
// Constants
// ============================================================================

/// Maximum XTGETTCAP buffer size (64KB)
const MAX_XTGETTCAP_BUFFER: usize = 64 * 1024;
const TITLE_STACK_LIMIT: usize = 10;
const PALETTE_STACK_LIMIT: usize = 10;

// ============================================================================
// Helper functions
// ============================================================================

/// Convert CSI parameter to usize with default value.
/// CSI parameters treat 0 as "default" (usually 1).
#[inline]
const fn param_or_default(param: u16, default: usize) -> usize {
    if param == 0 {
        default
    } else {
        param as usize
    }
}

/// Get cursor style and blink state from DECSCUSR parameter.
/// Returns (CursorStyle, blink) or None for invalid parameter.
#[inline]
const fn cursor_style_from_decscusr(param: u16) -> Option<(CursorStyle, bool)> {
    match param {
        0 | 1 => Some((CursorStyle::Block, true)), // Default / blinking block
        2 => Some((CursorStyle::Block, false)),    // Steady block
        3 => Some((CursorStyle::Underline, true)), // Blinking underline
        4 => Some((CursorStyle::Underline, false)), // Steady underline
        5 => Some((CursorStyle::Bar, true)),       // Blinking bar
        6 => Some((CursorStyle::Bar, false)),      // Steady bar
        _ => None,
    }
}

use super::grid::{CellAttrs, Color, CursorStyle, Grid, UnderlineStyle};
use super::sixel::SixelDecoder;
use super::{
    DcsHandler, ImageRegistry, Notification, NotificationProgress, TerminalImage,
};

use std::collections::{HashMap, VecDeque};

use crate::utils::color::parse_osc_color;

/// Keep the prefix of each field even if a multibyte character left
/// a few bytes unused at the end of a truncated chunk.
pub struct PendingNotification {
    message: Notification,
    title_full: bool,
    body_full: bool,
}

/// vte::Perform implementation
/// Holds reference to Grid and directly applies parsed results
pub struct Performer<'a> {
    pub printed: bool,
    pub grid: &'a mut Grid,
    pub clipboard: &'a mut super::Clipboard,
    pty: &'a super::Pty,
    /// PTY response buffer (borrowed, not owned)
    pub pty_response: &'a mut Vec<u8>,
    pub dcs_handler: &'a mut Option<DcsHandler>,
    pub images: &'a mut ImageRegistry,
    /// Newly produced or updated image IDs that need GPU texture re-upload.
    /// Sixel/Kitty decoders push here when an image is registered.
    pub dirty_image_ids: &'a mut std::collections::HashSet<u32>,
    /// Cell width (pixels)
    cell_width: u32,
    /// Cell height (pixels)
    cell_height: u32,
    /// Current directory (OSC 7 or 1337)
    pub current_dir: &'a mut Option<String>,
    /// Permit OSC 52 clipboard queries
    allow_clipboard_read: bool,
    /// Notification history
    pub notifications: &'a mut VecDeque<Notification>,
    /// Monotonically increasing counter for toast detection
    pub notification_seq: &'a mut u64,
    /// Active progress bar state
    pub progress: &'a mut NotificationProgress,
    /// Pending (incomplete) OSC 99 notifications
    pub pending_notifications: &'a mut HashMap<String, PendingNotification>,
    /// Whether notifications are enabled
    pub notifications_enabled: &'a bool,
    /// Terminator of the OSC being handled; replies use the same one
    osc_st: &'static str,
}

impl<'a> Performer<'a> {
    pub fn new(
        grid: &'a mut Grid,
        clipboard: &'a mut super::Clipboard,
        pty: &'a super::Pty,
        dcs_handler: &'a mut Option<DcsHandler>,
        images: &'a mut ImageRegistry,
        dirty_image_ids: &'a mut std::collections::HashSet<u32>,
        cell_width: u32,
        cell_height: u32,
        current_dir: &'a mut Option<String>,
        allow_clipboard_read: bool,
        pty_response: &'a mut Vec<u8>,
        notifications: &'a mut VecDeque<Notification>,
        notification_seq: &'a mut u64,
        progress: &'a mut NotificationProgress,
        pending_notifications: &'a mut HashMap<String, PendingNotification>,
        notifications_enabled: &'a bool,
    ) -> Self {
        Self {
            grid,
            clipboard,
            pty,
            pty_response,
            dcs_handler,
            images,
            dirty_image_ids,
            cell_width,
            cell_height,
            current_dir,
            allow_clipboard_read,
            notifications,
            notification_seq,
            progress,
            pending_notifications,
            notifications_enabled,
            printed: false,
            osc_st: "\x1b\\",
        }
    }
}

impl<'a> Perform for Performer<'a> {
    /// Handle printable character
    fn print(&mut self, c: char) {
        self.grid.vt_ground = true;
        if self.grid.repeat_unchanged(c) { return; }
        self.grid.output_changed = true;
        self.printed = true;
        self.grid.put_char(c);
    }

    /// Handle C0/C1 control character
    fn execute(&mut self, byte: u8) {
        let cursor = (self.grid.cursor_row, self.grid.cursor_col);
        match byte {
            0x08 => self.grid.backspace(), // BS
            0x09 => self.grid.tab(),       // HT
            0x0A | 0x0B | 0x0C => {
                // LF, VT, FF (with LNM set, also a carriage return)
                self.line_feed(false);
            }
            0x0D => self.grid.carriage_return(),     // CR
            0x0E => self.grid.shift_out(),           // SO - activate G1 charset
            0x0F => self.grid.shift_in(),            // SI - activate G0 charset
            0x07 => self.grid.bell_triggered = true, // BEL
            _ => {
                trace!("Unhandled control character: 0x{:02x}", byte);
            }
        }
        // Synchronized updates can finish inside a PTY batch. Otherwise
        // the terminal compares cursor positions at the batch boundaries.
        self.grid.output_changed |= self.grid.synchronized_update() && self.grid.cursor_visible()
            && cursor != (self.grid.cursor_row, self.grid.cursor_col);
    }

    /// Handle CSI sequence
    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        self.grid.vt_ground = true;
        let param0 = params.iter().next().and_then(|p| p.first()).copied().unwrap_or(0);
        // Multi-parameter T and M are also used for mouse reports. Never
        // interpret their first coordinate as a scroll or line deletion.
        if intermediates.is_empty() && matches!(action, 'T' | 'M' | '^')
            && (ignore || params.len() != 1 || params.iter().any(|p| p.len() != 1))
        {
            return;
        }
        // Replies, saved state, input modes and future text attributes
        // do not paint. Track the resolved position even for relative
        // motion, which may stop at a margin. Modes handle their own
        // display effects, including changes in multi-parameter commands.
        let cursor = (self.grid.cursor_row, self.grid.cursor_col);
        self.grid.output_changed |= matches!((action, intermediates),
            ('L' | 'M' | 'P' | '@' | 'S' | 'T' | '^', [])
            | ('p', [b'!']));

        match (action, intermediates) {
            // Cursor movement
            // === Cursor Movement (CUU/CUD/CUF/CUB/CNL/CPL) ===
            ('A' | 'k', []) => {
                // CUU / VPB - Cursor Up Ps times (default 1)
                self.grid.move_cursor_up(param_or_default(param0, 1));
            }
            ('B', []) => {
                // CUD - Cursor Down Ps times (default 1)
                self.grid.move_cursor_down(param_or_default(param0, 1));
            }
            ('C', []) => {
                // CUF - Cursor Forward Ps times (default 1)
                self.grid.move_cursor_forward(param_or_default(param0, 1));
            }
            ('D' | 'j', []) => {
                // CUB / HPB - Cursor Backward Ps times (default 1)
                self.grid.move_cursor_backward(param_or_default(param0, 1));
            }
            ('E', []) => {
                // CNL - Cursor Next Line Ps times (default 1)
                self.grid.move_cursor_down(param_or_default(param0, 1));
                self.grid.carriage_return();
            }
            ('F', []) => {
                // CPL - Cursor Previous Line Ps times (default 1)
                self.grid.move_cursor_up(param_or_default(param0, 1));
                self.grid.carriage_return();
            }
            ('H' | 'f', []) => {
                // CUP - Cursor Position (row ; col, 1-based, default 1;1)
                let row = param_or_default(param0, 1);
                let col = params.iter().nth(1)
                    .and_then(|p| p.first().copied())
                    .map(|v| param_or_default(v, 1))
                    .unwrap_or(1);
                self.grid.move_cursor_to(row, col);
            }
            ('G' | '`', []) => {
                // CHA / HPA - Cursor Horizontal Absolute (column, 1-based)
                self.grid.move_cursor_to_col(param_or_default(param0, 1));
            }
            ('a', []) => {
                // HPR - Horizontal Position Relative
                self.grid.move_cursor_forward(param_or_default(param0, 1));
            }
            ('e', []) => {
                // VPR - Vertical Position Relative
                self.grid.move_cursor_down(param_or_default(param0, 1));
            }
            ('I', []) => {
                // CHT - Cursor Forward Tabulation
                self.grid.tab_forward(param_or_default(param0, 1));
            }
            ('Z', []) => {
                // CBT - Cursor Backward Tabulation
                self.grid.tab_backward(param_or_default(param0, 1));
            }
            ('d', []) => {
                // VPA - Vertical Position Absolute (row, 1-based)
                self.grid
                    .move_cursor_to(param_or_default(param0, 1), self.grid.cursor_col + 1);
            }
            ('q', [b'"']) => match param0 {
                1 => self.grid.set_attr(CellAttrs::PROTECTED),
                0 | 2 => self.grid.clear_attr(CellAttrs::PROTECTED),
                _ => {}
            },
            ('J', [b'?']) => self.grid.selective_erase(param0, true),
            ('K', [b'?']) => self.grid.selective_erase(param0, false),
            ('J', []) => {
                self.grid.erase_in_display(param0);
            }
            ('K', []) => {
                // EL - Erase in Line
                self.grid.erase_in_line(param0);
            }
            // === Line/Character Operations ===
            ('L', []) => {
                // IL - Insert Ps blank lines (default 1)
                self.grid.insert_lines(param_or_default(param0, 1));
            }
            ('M', []) => {
                // DL - Delete Ps lines (default 1)
                self.grid.delete_lines(param_or_default(param0, 1));
            }
            ('P', []) => {
                // DCH - Delete Ps characters (default 1)
                self.grid.delete_chars(param_or_default(param0, 1));
            }
            ('@', []) => {
                // ICH - Insert Ps blank characters (default 1)
                self.grid.insert_chars(param_or_default(param0, 1));
            }
            ('X', []) => {
                // ECH - Erase Ps characters (default 1)
                self.grid.erase_chars(param_or_default(param0, 1));
            }
            // === Scrolling ===
            ('S', []) => {
                // SU - Scroll Up Ps lines (default 1)
                self.grid.scroll_up(param_or_default(param0, 1));
            }
            ('S', [b'?']) => {
                // XTSMGRAPHICS - query graphics attributes:
                // Pi 1 = color registers, 2 = sixel geometry, 3 = ReGIS (none).
                // Pa 1 = read, 2 = reset, 3 = set, 4 = read maximum. Sizes are
                // fixed, so set and reset answer with the current value.
                let pa = params.iter().nth(1).and_then(|p| p.first().copied()).unwrap_or(0);
                let reply = match (param0, pa) {
                    (1, 1..=4) => format!("\x1b[?1;0;{}S", super::sixel::COLOR_REGISTERS),
                    (2, 1..=4) => {
                        let w = (self.grid.cols() as u32 * self.cell_width).min(16384);
                        let h = (self.grid.rows() as u32 * self.cell_height).min(16384);
                        format!("\x1b[?2;0;{w};{h}S")
                    }
                    (1 | 2, _) => format!("\x1b[?{param0};2;0S"),
                    _ => format!("\x1b[?{param0};1;0S"),
                };
                self.pty_response.extend_from_slice(reply.as_bytes());
            }
            ('@' | 'A', [b' ']) => self.grid.edit_columns(0, param_or_default(param0, 1), action == 'A'),
            ('T' | '^', []) => {
                // SD - Scroll Down Ps lines (default 1)
                self.grid.scroll_down(param_or_default(param0, 1));
            }
            ('s', []) => {
                // SCOSC - Save Cursor Position
                self.grid.save_cursor();
            }
            ('u', []) => {
                // SCORC - Restore Cursor Position
                self.grid.restore_cursor();
            }
            ('n', []) => {
                // DSR - Device Status Report
                match param0 {
                    5 => {
                        // Status report: report normal operation
                        self.pty_response.extend_from_slice(b"\x1b[0n");
                    }
                    6 => {
                        // Cursor position report: ESC [ row ; col R
                        let top = if self.grid.modes.origin_mode { self.grid.scroll_region().0 } else { 0 };
                        let row = self.grid.cursor_row.saturating_sub(top) + 1;
                        let col = (self.grid.cursor_col + 1).min(self.grid.cols());
                        self.pty_response
                            .extend_from_slice(format!("\x1b[{};{}R", row, col).as_bytes());
                    }
                    _ => {}
                }
            }
            ('w', [b'$']) if param0 == 1 => self.pty_response.extend_from_slice(self.grid.cursor_report().as_bytes()),
            ('w', [b'$']) if param0 == 2 => self.grid.report_tab_stops(self.pty_response),
            // DECRQDE reports the full page, independent of scrolling margins.
            ('v', [b'"']) if !ignore && params.len() == 1 && param0 == 0 => {
                let (rows, cols) = (self.grid.rows(), self.grid.cols());
                self.pty_response.extend_from_slice(format!("\x1b[{rows};{cols};1;1;1\"w").as_bytes());
            }
            // DECRQTSR: no restorable terminal state string.
            ('u', [b'$']) if !ignore && params.len() == 1 && param0 == 1 => {
                self.pty_response.extend_from_slice(b"\x1bP0$s\x1b\\");
            }
            ('n', [b'?']) if !ignore && param0 == 63 && params.len() <= 2
                && params.iter().all(|p| p.len() == 1) => {
                // No DEC macros. Echo the request identifier with the empty checksum.
                let id = params.iter().nth(1).map_or(0, |p| p[0]);
                self.pty_response.extend_from_slice(format!("\x1bP{id}!~0000\x1b\\").as_bytes());
            }
            ('n', [b'?']) if !ignore && params.len() == 1 && matches!(param0, 25 | 26 | 62 | 75 | 85) => {
                self.pty_response.extend_from_slice(match param0 {
                    25 => b"\x1b[?21n",       // User-defined keys locked
                    26 => b"\x1b[?27;0;0;5n", // PC keyboard, language unspecified
                    62 => b"\x1b[0*{",        // No macro storage
                    75 => b"\x1b[?70n",       // Normal operation
                    _ => b"\x1b[?83n",        // DEC multiple sessions not configured
                });
            }
            // DEC printer and locator status. Ordinary mouse tracking is not a DEC locator.
            ('n', [b'?']) if param0 == 15 => self.pty_response.extend_from_slice(b"\x1b[?13n"),
            ('n', [b'?']) if param0 == 55 => self.pty_response.extend_from_slice(b"\x1b[?53n"),
            ('n', [b'?']) if param0 == 56 => self.pty_response.extend_from_slice(b"\x1b[?57;0n"),
            ('n', [b'?']) if param0 == 998 => {
                self.pty_response.extend_from_slice(self.grid.visibility_report());
            }
            // DECREQTPARM uses the conventional VT response for a pseudo-terminal.
            ('x', []) if !ignore && params.len() == 1 && param0 <= 1 => {
                self.pty_response.extend_from_slice(if param0 == 0 {
                    b"\x1b[2;1;1;128;128;1;0x"
                } else {
                    b"\x1b[3;1;1;128;128;1;0x"
                });
            }
            ('s' | 'r' | 't', [b'?']) if !ignore => {
                for mode in params.iter().filter_map(|p| p.first().copied()) {
                    // Only independent switches. Buffer transitions, mouse tracking
                    // groups and synchronized updates have separate lifetimes.
                    if !matches!(mode, 1 | 5..=8 | 12 | 25 | 45 | 66 | 67 | 80 | 1004..=1006 | 1007
                        | 1010 | 1011 | 1015 | 1016 | 1037 | 2004 | 2031 | 2033 | 2048 | 8452) { continue; }
                    let Some(current) = self.grid.is_mode_set(mode) else { continue };
                    if action == 't' {
                        self.handle_decset(mode, !current);
                        continue;
                    }
                    let saved = self.grid.saved_modes.iter_mut().find(|(id, _)| *id == mode);
                    match (action, saved) {
                        ('s', Some(entry)) => entry.1 = current,
                        ('s', None) => self.grid.saved_modes.push((mode, current)),
                        ('r', Some(&mut (_, value))) if value != current => self.handle_decset(mode, value),
                        _ => {}
                    }
                }
            }
            ('n', [b'?']) if param0 == 996 => {
                self.pty_response.extend_from_slice(self.grid.theme_report());
            }
            ('n', [b'?']) if param0 == 6 => {
                // DECXCPR - Extended cursor position report: CSI ? row ; col ; page R
                let top = if self.grid.modes.origin_mode { self.grid.scroll_region().0 } else { 0 };
                let row = self.grid.cursor_row.saturating_sub(top) + 1;
                let col = (self.grid.cursor_col + 1).min(self.grid.cols());
                self.pty_response.extend_from_slice(format!("\x1b[?{row};{col};1R").as_bytes());
            }
            ('c', []) if param0 == 0 => {
                // DA1 - Primary Device Attributes
                // 62: VT220, 4: Sixel, 22: ANSI color
                log::debug!("DA1 query: responding with device attributes");
                self.pty_response.extend_from_slice(b"\x1b[?62;4;22c");
            }
            ('c', [b'>']) => {
                // DA2 - Secondary Device Attributes
                // >Pp;Pv;Pc c (Pp=terminal type, Pv=firmware version, Pc=ROM number)
                // 1: VT220, 100: bcon version 0.1.0 (encoded as 100), 0: ROM
                self.pty_response.extend_from_slice(b"\x1b[>1;100;0c");
            }
            ('c', [b'=']) => {
                // DA3 - Tertiary Device Attributes (Unit ID)
                // =XXXXXXXX ST (hex unit id)
                self.pty_response
                    .extend_from_slice(b"\x1bP!|00000000\x1b\\");
            }
            ('q', [b'>']) => {
                // XTVERSION - Terminal version query
                // DCS > | Pt ST
                self.pty_response
                    .extend_from_slice(concat!("\x1bP>|bcon ", env!("CARGO_PKG_VERSION"), "\x1b\\").as_bytes());
            }
            ('b', []) => {
                // REP - Repeat preceding graphic character Ps times (default 1)
                self.grid.repeat_char(param_or_default(param0, 1));
            }
            ('x', [b'*']) if param0 <= 2 => self.grid.attribute_extent = param0,
            // FbTerm's terminfo uses bare CSI } for setaf, setab and initc.
            ('}', []) if !ignore && matches!(params.len(), 2 | 5) => {
                let mut values = [0u8; 5];
                for (out, p) in values.iter_mut().zip(params.iter()) {
                    let [value] = *p else { return };
                    let Ok(value) = u8::try_from(value) else { return };
                    *out = value;
                }
                match &values[..params.len()] {
                    [1, index] => self.grid.set_fg(Color::Indexed(*index)),
                    [2, index] => self.grid.set_bg(Color::Indexed(*index)),
                    [3, index, r, g, b] => self.grid.set_palette_color(*index, *r, *g, *b),
                    _ => {}
                }
            }
            ('}' | '~', [b'\'']) => self.grid.edit_columns(self.grid.cursor_col, param_or_default(param0, 1), action == '}'),
            ('|', [b'#']) | ('x' | 'z' | '{' | 'v' | 'r' | 't', [b'$']) => {
                if ignore || params.iter().any(|p| p.len() != 1) { return; }
                let mut args = params.iter().map(|p| usize::from(p[0]));
                let fill = if action == 'x' {
                    let Some(code @ (32..=126 | 160..=255)) = args.next() else { return };
                    Some(char::from(code as u8))
                } else { None };
                let bounds = std::array::from_fn(|_| args.next().unwrap_or(0));
                let Some((rows, cols)) = self.grid.rectangle(bounds) else { return };
                match action {
                    'v' if params.len() <= 8 => {
                        // DECCRA page parameters both refer to the only active page.
                        let top = args.nth(1).unwrap_or(1);
                        let left = args.next().unwrap_or(1);
                        self.grid.copy_rectangle(rows, cols, top, left);
                    }
                    'v' => {}
                    'r' | 't' => {
                        let all = CellAttrs::BOLD | CellAttrs::UNDERLINE | CellAttrs::BLINK | CellAttrs::INVERSE;
                        let (mut set, mut clear, mut toggle) = (CellAttrs::empty(), CellAttrs::empty(), CellAttrs::empty());
                        // Fold the ordered operations once, including repeated reversals.
                        for code in args.chain((params.len() <= 4).then_some(0)) {
                            let attr = match code {
                                0 => all,
                                1 | 22 => CellAttrs::BOLD,
                                4 | 24 => CellAttrs::UNDERLINE,
                                5 | 25 => CellAttrs::BLINK,
                                7 | 27 => CellAttrs::INVERSE,
                                8 | 28 => CellAttrs::HIDDEN, // xterm extension, excluded from code 0
                                _ => continue,
                            };
                            if action == 't' {
                                if code <= 8 { toggle.toggle(attr); }
                            } else if code == 0 || code >= 22 {
                                clear.insert(attr);
                                set.remove(attr);
                            } else {
                                set.insert(attr);
                                clear.remove(attr);
                            }
                        }
                        self.grid.change_rectangle_attrs(rows, cols, set, clear, toggle);
                    }
                    _ if args.next().is_some() => {}
                    '|' => {
                        let sgr = self.grid.rectangle_sgr(rows, cols);
                        self.pty_response.extend_from_slice(format!("\x1b[{sgr}m").as_bytes());
                    }
                    _ => self.grid.edit_rectangle(rows, cols, fill, action == '{'),
                }
            }
            ('P' | 'Q', [b'#']) => self.xterm_palette(action, params),
            ('R', [b'#']) => {
                let depth = self.grid.palette_depth;
                let last = self.grid.xterm_palettes.len();
                self.pty_response.extend_from_slice(format!("\x1b[?{depth};{last}#Q").as_bytes());
            }
            ('S', [b'#']) => {
                let depth = self.grid.title_stack.len();
                self.pty_response.extend_from_slice(format!("\x1b[{depth};{TITLE_STACK_LIMIT}#S").as_bytes());
            }
            ('{' | 'p', [b'#']) => {
                // XTPUSHSGR. vte represents an omitted parameter as a single zero.
                let mask = if params.len() == 1 && param0 == 0 {
                    u32::MAX
                } else {
                    params.iter().fold(0, |mask, p| match p[0] {
                        10 => mask | (1 << 30),
                        11 => mask | (1 << 31),
                        n @ 1..=31 => mask | (1 << n),
                        _ => mask,
                    })
                };
                self.grid.push_sgr(mask);
            }
            ('}' | 'q', [b'#']) => self.grid.pop_sgr(),
            ('m', []) => {
                // SGR - Select Graphic Rendition
                self.handle_sgr(params);
            }
            ('m', [b'?']) => {
                // XTQMODKEYS replies can be replayed verbatim (XTMODKEYS).
                for p in params.iter() {
                    if p == [4] {
                        let level = self.grid.keyboard.modify_other_keys;
                        self.pty_response.extend_from_slice(format!("\x1b[>4;{level}m").as_bytes());
                    }
                }
            }
            ('n', [b'>']) if param0 == 4 => self.grid.keyboard.modify_other_keys = 0,
            ('m', [b'>']) => {
                if param0 == 4 {
                    let level = params.iter().nth(1).and_then(|p| p.first()).copied().unwrap_or(0);
                    // Out-of-range values (including xterm's disabled sentinel)
                    // must not accidentally enable level two.
                    if level <= 2 {
                        if level > 0 { self.grid.note_input_mode(); }
                        self.grid.keyboard.modify_other_keys = level as u8;
                    }
                } else if param0 == 0 && params.len() == 1 {
                    // CSI > m resets modifier options to their initial values.
                    self.grid.keyboard.modify_other_keys = 0;
                }
            }
            ('u', [b'>']) => {
                // Kitty keyboard: Push mode
                // CSI > flags u
                // Push current flags onto stack, then set new flags
                self.grid.note_input_mode();
                self.grid.keyboard.kitty_push(param0 as u32);
                trace!(
                    "Kitty keyboard: push flags={} (stack depth={})",
                    param0,
                    self.grid.keyboard.kitty_stack.len()
                );
            }
            ('u', [b'<']) => {
                // Kitty keyboard: Pop mode
                // CSI < count u - pop 'count' entries (default 1)
                let count = param0 as u16;
                self.grid.keyboard.kitty_pop(count);
                trace!(
                    "Kitty keyboard: pop count={} (now flags={}, stack depth={})",
                    if count == 0 { 1 } else { count },
                    self.grid.keyboard.kitty_flags,
                    self.grid.keyboard.kitty_stack.len()
                );
            }
            ('u', [b'?']) => {
                // Kitty keyboard: Query mode
                // Response: CSI ? flags u
                let flags = self.grid.keyboard.kitty_flags;
                let response = format!("\x1b[?{}u", flags);
                log::debug!(
                    "Kitty keyboard query: responding with flags={} ({:?})",
                    flags,
                    response
                );
                self.pty_response.extend_from_slice(response.as_bytes());
            }
            ('u', [b'=']) => {
                // Kitty keyboard: Set mode
                // CSI = flags ; mode u
                let flags = param0 as u32;
                let mode = params.iter().nth(1)
                    .and_then(|p| p.first().copied())
                    .unwrap_or(1);
                if flags != 0 && mode != 3 { self.grid.note_input_mode(); }
                match mode {
                    1 => self.grid.keyboard.kitty_flags = flags,   // set
                    2 => self.grid.keyboard.kitty_flags |= flags,  // or
                    3 => self.grid.keyboard.kitty_flags &= !flags, // not
                    _ => {}
                }
                trace!("Kitty keyboard: set flags={} mode={}", flags, mode);
            }
            // CTC controls horizontal stops. Line tabulation is unsupported.
            ('W', []) => match param0 {
                0 => self.grid.set_tab_stop(),
                2 => self.grid.clear_tab_stop(0),
                4 | 5 => self.grid.clear_tab_stop(3),
                _ => {}
            },
            ('W', [b'?']) if param0 == 5 => self.grid.reset_tab_stops(), // DECST8C
            ('g', []) => {
                // TBC - Tabulation Clear
                // 0: clear at current column, 3: clear all
                self.grid.clear_tab_stop(param0);
            }
            ('p', [b'!']) => {
                // DECSTR - Soft Terminal Reset
                self.grid.soft_reset();
            }
            ('h' | 'l', []) => {
                // SM / RM - Set / Reset ANSI modes (every parameter)
                let enable = action == 'h';
                for mode in params.iter().filter_map(|p| p.first().copied()) {
                    match mode {
                        4 => self.grid.modes.insert_mode = enable,       // IRM
                        20 => self.grid.modes.linefeed_newline = enable, // LNM
                        _ => trace!("Unhandled SM/RM mode: {}", mode),
                    }
                }
            }
            ('p', [b'?', b'$']) | ('p', [b'$']) => {
                // DECRQM - DEC Request Mode
                // CSI ? Ps $ p → response: CSI ? Ps ; Pm $ y
                // Pm: 0=not recognized, 1=set, 2=reset, 3=permanently set, 4=permanently reset
                let is_dec = intermediates.contains(&b'?');
                if is_dec {
                    let pm = match self.grid.is_mode_set(param0) {
                        Some(true) => 1,  // Set
                        Some(false) => 2, // Reset
                        None => 0,        // Not recognized
                    };
                    let response = format!("\x1b[?{};{}$y", param0, pm);
                    self.pty_response.extend_from_slice(response.as_bytes());
                } else {
                    // ANSI mode query
                    let pm = match param0 {
                        4 => 2 - u8::from(self.grid.modes.insert_mode),
                        20 => 2 - u8::from(self.grid.modes.linefeed_newline),
                        _ => 0,
                    };
                    let response = format!("\x1b[{};{}$y", param0, pm);
                    self.pty_response.extend_from_slice(response.as_bytes());
                }
            }
            ('r', []) => {
                // DECSTBM - Set Top and Bottom Margins
                let top = param0 as usize;
                let bottom = params.iter().nth(1)
                    .and_then(|p| p.first().copied())
                    .unwrap_or(0) as usize;
                self.grid.set_scroll_region(top, bottom);
            }
            ('h', [b'?']) => {
                // DECSET (Set Private Mode) - supports multiple params: CSI ? Pm ; Pm ; ... h
                for p in params.iter() {
                    if let Some(&mode) = p.first() {
                        self.handle_decset(mode, true);
                    }
                }
            }
            ('l', [b'?']) => {
                // DECRST (Reset Private Mode) - supports multiple params: CSI ? Pm ; Pm ; ... l
                for p in params.iter() {
                    if let Some(&mode) = p.first() {
                        self.handle_decset(mode, false);
                    }
                }
            }
            ('q', [b' ']) => {
                // DECSCUSR - Set Cursor Style (Ps SP q)
                // 0/1: blinking block, 2: steady block, 3/4: underline, 5/6: bar
                if let Some((style, blink)) = cursor_style_from_decscusr(param0) {
                    self.grid.output_changed |= self.grid.cursor_visible()
                        && (self.grid.cursor.style != style || self.grid.cursor.blink != blink);
                    self.grid.cursor.style = style;
                    self.grid.cursor.blink = blink;
                }
            }
            ('t', []) => {
                // XTWINOPS - Window manipulation
                trace!("CSI t: param0={}", param0);
                match param0 {
                    14 => {
                        // Report window size in pixels
                        // Response: CSI 4 ; height ; width t
                        let width_px = self.grid.cols() as u32 * self.cell_width;
                        let height_px = self.grid.rows() as u32 * self.cell_height;
                        trace!("CSI 14 t: responding {}x{} pixels", width_px, height_px);
                        self.pty_response.extend_from_slice(
                            format!("\x1b[4;{};{}t", height_px, width_px).as_bytes(),
                        );
                    }
                    16 => {
                        // Report cell size in pixels
                        // Response: CSI 6 ; height ; width t
                        trace!(
                            "CSI 16 t: responding cell {}x{}",
                            self.cell_width,
                            self.cell_height
                        );
                        self.pty_response.extend_from_slice(
                            format!("\x1b[6;{};{}t", self.cell_height, self.cell_width).as_bytes(),
                        );
                    }
                    18 => {
                        // Report window size in characters
                        // Response: CSI 8 ; rows ; cols t
                        trace!(
                            "CSI 18 t: responding {}x{} chars",
                            self.grid.cols(),
                            self.grid.rows()
                        );
                        self.pty_response.extend_from_slice(
                            format!("\x1b[8;{};{}t", self.grid.rows(), self.grid.cols()).as_bytes(),
                        );
                    }
                    19 => {
                        // Report screen size in characters: CSI 9 ; rows ; cols t
                        self.pty_response.extend_from_slice(
                            format!("\x1b[9;{};{}t", self.grid.rows(), self.grid.cols()).as_bytes(),
                        );
                    }
                    22 => {
                        // Push the window title (xterm keeps at most 10)
                        let ps = params.iter().nth(1).and_then(|p| p.first().copied()).unwrap_or(0);
                        if matches!(ps, 0 | 2) {
                            if self.grid.title_stack.len() >= TITLE_STACK_LIMIT {
                                self.grid.title_stack.remove(0);
                            }
                            let title = self.grid.window_title.clone();
                            self.grid.title_stack.push(title);
                        }
                    }
                    23 => {
                        // Pop the window title
                        let ps = params.iter().nth(1).and_then(|p| p.first().copied()).unwrap_or(0);
                        if matches!(ps, 0 | 2) {
                            if let Some(title) = self.grid.title_stack.pop() {
                                self.grid.window_title = title;
                            }
                        }
                    }
                    _ => {
                        trace!("XTWINOPS: unsupported operation {}", param0);
                    }
                }
            }
            _ => {
                trace!(
                    "Unhandled CSI: action='{}', intermediates={:?}, params={:?}",
                    action,
                    intermediates,
                    params
                );
            }
        }
        self.grid.output_changed |= self.grid.synchronized_update() && self.grid.cursor_visible()
            && cursor != (self.grid.cursor_row, self.grid.cursor_col);
    }

    /// Handle escape sequence
    fn esc_dispatch(&mut self, intermediates: &[u8], _ignore: bool, byte: u8) {
        self.grid.vt_ground = true;
        // Saving state, changing the charset and terminating a control
        // string leave the displayed cells alone.
        let cursor = (self.grid.cursor_row, self.grid.cursor_col);
        self.grid.output_changed |= matches!((byte, intermediates),
            (b'c', []) | (b'8', [b'#']));
        match (byte, intermediates) {
            (b'=' | b'>', []) => self.handle_decset(66, byte == b'='),
            (b'6' | b'9', []) => self.grid.column_index(byte == b'6'),
            (b'D', []) => {
                // IND - Index (move cursor down 1 line, with scroll)
                self.grid.linefeed();
            }
            (b'E', []) => {
                // NEL - Next Line
                self.grid.carriage_return();
                self.grid.linefeed();
            }
            (b'M', []) => {
                // RI - Reverse Index (move cursor up 1 line)
                self.grid.reverse_index();
            }
            (b'c', []) => {
                // RIS - Full Reset
                self.grid.reset();
                *self.progress = Default::default();
                *self.current_dir = None;
                self.images.clear();
                self.dcs_handler.take();
            }
            (b'7', []) => {
                // DECSC - Save Cursor
                self.grid.save_dec_cursor();
            }
            (b'8', []) => {
                // DECRC - Restore Cursor
                self.grid.restore_dec_cursor();
            }
            (b'H', []) => {
                // HTS - Horizontal Tab Set
                self.grid.set_tab_stop();
            }
            // SCS - Select Character Set (G0)
            (b'B', [b'(']) => {
                // ESC ( B → ASCII
                self.grid.set_charset_g0(super::grid::Charset::Ascii);
            }
            (b'0', [b'(']) => {
                // ESC ( 0 → DEC Special Graphics (line drawing)
                self.grid.set_charset_g0(super::grid::Charset::DecSpecial);
            }
            // SCS - Select Character Set (G1)
            (b'B', [b')']) => {
                // ESC ) B → ASCII
                self.grid.set_charset_g1(super::grid::Charset::Ascii);
            }
            (b'0', [b')']) => {
                // ESC ) 0 → DEC Special Graphics
                self.grid.set_charset_g1(super::grid::Charset::DecSpecial);
            }
            // Other charset designators - treat as ASCII
            (_, [b'(']) => {
                trace!("Unsupported G0 designator 0x{:02x}, using ASCII", byte);
                self.grid.set_charset_g0(super::grid::Charset::Ascii);
            }
            (_, [b')']) => {
                trace!("Unsupported G1 designator 0x{:02x}, using ASCII", byte);
                self.grid.set_charset_g1(super::grid::Charset::Ascii);
            }
            (b'8', [b'#']) => {
                // DECALN - Screen Alignment Pattern
                self.grid.screen_alignment();
            }
            _ => {
                trace!(
                    "Unhandled ESC: byte=0x{:02x}, intermediates={:?}",
                    byte,
                    intermediates
                );
            }
        }
        self.grid.output_changed |= self.grid.synchronized_update() && self.grid.cursor_visible()
            && cursor != (self.grid.cursor_row, self.grid.cursor_col);
    }

    /// DCS sequence start
    fn hook(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        trace!(
            "DCS hook: action='{}', intermediates={:?}, params={:?}",
            action,
            intermediates,
            params.iter().map(|p| p.to_vec()).collect::<Vec<_>>()
        );

        match (action, intermediates) {
            // Sixel: DCS q or DCS P q
            ('q', []) | ('q', [b'0'..=b'9']) => {
                trace!("Sixel DCS started");
                let params: Vec<u16> = params.iter().map(|p| p.first().copied().unwrap_or(0)).collect();
                *self.dcs_handler = Some(DcsHandler::Sixel(SixelDecoder::with_registers(&params, self.grid.sixel_registers.as_ref())));
            }
            // XTGETTCAP: DCS + q Pt ST
            ('q', [b'+']) => {
                trace!("XTGETTCAP query started");
                *self.dcs_handler = Some(DcsHandler::XtGetTcap(Vec::new()));
            }
            // DECRQSS: DCS $ q Pt ST
            ('q', [b'$']) => {
                trace!("DECRQSS query started");
                *self.dcs_handler = Some(DcsHandler::Decrqss(Vec::new()));
            }
            _ => {}
        }
    }

    /// Data within DCS sequence
    fn put(&mut self, byte: u8) {
        match self.dcs_handler {
            Some(DcsHandler::Sixel(ref mut decoder)) => {
                decoder.push(byte);
            }
            Some(DcsHandler::XtGetTcap(ref mut buffer)) => {
                if buffer.len() < MAX_XTGETTCAP_BUFFER {
                    buffer.push(byte);
                } else {
                    *self.dcs_handler = None;
                }
            }
            Some(DcsHandler::Decrqss(ref mut buffer)) => {
                if buffer.len() < 256 {
                    buffer.push(byte);
                }
            }
            None => {}
        }
    }

    /// DCS sequence end
    fn unhook(&mut self) {
        self.grid.vt_ground = true;
        if let Some(handler) = self.dcs_handler.take() {
            match handler {
                DcsHandler::XtGetTcap(buffer) => {
                    // Generate XTGETTCAP response
                    self.handle_xtgettcap(&buffer);
                }
                DcsHandler::Decrqss(buffer) => {
                    // Generate DECRQSS response
                    self.handle_decrqss(&buffer);
                }
                DcsHandler::Sixel(decoder) => {
                    let id = self.images.unnamed_id();
                    if let Some(sixel_img) = decoder.finish_with_registers(id, self.grid.sixel_registers.as_mut()) {
                        info!(
                            "Sixel image decode complete: {}x{} (id={})",
                            sixel_img.width, sixel_img.height, sixel_img.id
                        );
                        self.grid.output_changed = true;
                        // Convert SixelImage to TerminalImage
                        let term_img = TerminalImage::new(sixel_img.id, sixel_img.width, sixel_img.height, sixel_img.data);
                        let img_id = self.images.insert_for_grid(self.grid, term_img, false);
                        self.images.prune_evicted(self.grid);
                        // Mark for GPU texture upload — without this the
                        // renderer never sees the new pixel data and the
                        // placement renders as a solid black rectangle.
                        self.dirty_image_ids.insert(img_id);
                        // Place image on grid
                        if let Some(image) = self.images.get(img_id) {
                            let superseded = self.grid.place_sixel(
                                img_id,
                                image.width,
                                image.height,
                                self.cell_width,
                                self.cell_height,
                            );
                            // `mpv --vo=sixel` replays the same absolute
                            // cell every frame because it resets the cursor
                            // before each DCS. Reclaim the RGBA backing
                            // buffer and GPU texture of the frame we just
                            // superseded so neither the image registry nor
                            // the texture cache grows unbounded.
                            for old_id in superseded {
                                if !self.images.unnamed.contains(&old_id) { continue; }
                                self.images.remove(old_id);
                                self.dirty_image_ids.insert(old_id);
                            }
                        }
                    }
                }
            }
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], bell_terminated: bool) {
        if params.is_empty() {
            return;
        }
        // xterm answers with the terminator the request used.
        self.osc_st = if bell_terminated { "\x07" } else { "\x1b\\" };

        let cmd = std::str::from_utf8(params[0]).unwrap_or("");
        // Only setters that affect the display request a frame. OSC 4
        // and 10–12 can contain both queries and changes in one command.
        trace!("OSC dispatch: cmd={}, params.len()={}", cmd, params.len());
        match cmd {
            "0" | "1" | "2" => self.handle_osc_title(params),
            "4" => self.handle_osc_4(params),
            "776" if params.len() == 2 && params[1] == b"?" && self.grid.cell_baseline > 0 => {
                let response = format!("\x1b]776;{};{};{}{}", self.cell_width, self.cell_height,
                    self.grid.cell_baseline, self.osc_st);
                self.pty_response.extend_from_slice(response.as_bytes());
            }
            "666" if !bell_terminated => self.vte_progress(&params[1..]),
            "22" => self.handle_pointer_shape(params.get(1).copied().unwrap_or_default()),
            "21" | "30001" | "30101" => self.handle_color_control(params),
            "7" => self.handle_osc_7(params),
            "1337" => {
                // CurrentDir is plain text, not an OSC 7 URI. Preserve '=' and ';'.
                let data = osc_rest(params, 1);
                if matches!(data.as_ref(), b"SetMark" | b"SetMark=" | b"SetMark=saveCursorLine") {
                    self.grid.mark_cursor_line();
                } else if let Some(path) = data.strip_prefix(b"CurrentDir=") {
                    self.report_directory(path);
                }
            }
            "8" => self.handle_osc_8(params),
            "10" | "11" | "12" | "39" | "49" => self.handle_dynamic_colors(params),
            "17" | "19" | "117" | "119" => {
                let bg = cmd.ends_with("17");
                let grid = &mut self.grid;
                let (slot, default) = if bg {
                    (&mut grid.colors.selection_bg, grid.default_colors.selection_bg)
                } else {
                    (&mut grid.colors.selection_fg, grid.colors.fg.unwrap_or(grid.default_colors.fg))
                };
                if cmd.len() == 3 {
                    *slot = None;
                } else if let Some(&spec) = params.get(1) {
                    if spec == b"?" {
                        let (r, g, b) = slot.unwrap_or(default);
                        let reply = format!("\x1b]{cmd};{}{}", x11_rgb(r, g, b), self.osc_st);
                        self.pty_response.extend_from_slice(reply.as_bytes());
                    } else if let Some(rgb) = parse_osc_color(spec) {
                        *slot = Some(rgb);
                    }
                }
            }
            "66" if params.len() >= 3 => {
                let width = std::str::from_utf8(params[1]).unwrap_or_default().split(':')
                    .find_map(|s| s.strip_prefix("w=")?.parse().ok()).unwrap_or(0);
                if let Ok(text) = std::str::from_utf8(&osc_rest(params, 2)) {
                    self.grid.put_sized_text(text, width);
                }
            }
            "52" => self.handle_osc_52(params),
            "104" => self.handle_osc_104(params),
            "110" | "111" | "112" => self.set_dynamic_color(cmd.as_bytes()[2] - b'0' + 10, None),
            "9" => self.handle_osc_9(params),
            "777" if params.len() >= 4 && params[1] == b"notify" => {
                self.simple_notification(params[2], &osc_rest(params, 3));
            }
            "99" => self.handle_osc_99(params),
            "133" => self.handle_osc_133(params),
            _ => {
                trace!("Unhandled OSC: cmd={}", cmd);
            }
        }
    }
}

impl<'a> Performer<'a> {
    /// Handle DECSET (CSI ? Pm h) and DECRST (CSI ? Pm l) sequences.
    ///
    /// These control DEC private modes. DECSET enables, DECRST disables.
    /// Reference: <https://invisible-island.net/xterm/ctlseqs/ctlseqs.html#h3-Functions-using-CSI-_-which-begin-with-CSI>
    fn handle_decset(&mut self, mode: u16, enable: bool) {
        if enable && matches!(mode, 9 | 1000 | 1002..=1006 | 1015 | 1016) { self.grid.note_input_mode(); }
        if matches!(mode, 47 | 1047 | 1049) {
            self.grid.output_changed |= self.grid.is_alternate_screen() != enable;
        }
        match mode {
            // === DEC VT Modes ===
            1 => {
                // DECCKM: Application Cursor Keys
                // When set, cursor keys send application sequences (ESC O A/B/C/D)
                // instead of normal sequences (ESC [ A/B/C/D)
                self.grid.modes.application_cursor_keys = enable;
            }
            5 => {
                // DECSCNM: Screen Mode (reverse video)
                // When set, swap foreground/background for entire screen
                if self.grid.modes.reverse_video != enable {
                    self.grid.output_changed = true;
                    self.grid.modes.reverse_video = enable;
                    self.grid.mark_all_dirty();
                }
            }
            6 => {
                // DECOM: Origin Mode
                // When set, cursor addressing is relative to scroll region
                self.grid.modes.origin_mode = enable;
                // Move cursor to origin on mode change
                if enable {
                    let (top, _) = self.grid.scroll_region();
                    self.grid.cursor_row = top;
                } else {
                    self.grid.cursor_row = 0;
                }
                self.grid.cursor_col = 0;
            }
            7 => {
                // DECAWM: Auto-wrap Mode
                // When set, text wraps to next line at right margin
                self.grid.modes.auto_wrap = enable;
            }
            8 => self.grid.modes.auto_repeat = enable, // DECARM
            25 => {
                // DECTCEM: Text Cursor Enable Mode
                // When set, cursor is visible
                self.grid.output_changed |= self.grid.cursor_visible() != enable;
                self.grid.modes.cursor_visible = enable;
            }
            12 => {
                // Cursor blinking (att610)
                self.grid.output_changed |= self.grid.cursor_visible() && self.grid.cursor.blink != enable;
                self.grid.cursor.blink = enable;
            }
            47 => {
                // Alternate screen buffer (legacy form of 1047)
                if enable {
                    self.grid.enter_alternate_screen_1047();
                } else {
                    self.grid.leave_alternate_screen_1047();
                }
            }
            1015 => {
                // URXVT mouse encoding: CSI Cb ; Cx ; Cy M (decimal)
                if self.grid.modes.mouse_urxvt != enable {
                    self.grid.last_motion_report.set(None);
                    self.grid.modes.mouse_urxvt = enable;
                }
            }
            80 => {
                // DECSDM: Sixel Display Mode (no scrolling, image at top-left)
                self.grid.modes.sixel_display_mode = enable;
            }
            1070 => {
                if enable {
                    self.grid.sixel_registers = None;
                } else {
                    self.grid.sixel_registers.get_or_insert_default();
                }
            }
            8452 => {
                // Sixel graphics leave the cursor to the right of the image
                self.grid.modes.sixel_cursor_right = enable;
            }

            // === Xterm Extensions ===
            1047 => {
                // Alternate Screen Buffer (without save/restore cursor)
                if enable {
                    self.grid.enter_alternate_screen_1047();
                } else {
                    self.grid.leave_alternate_screen_1047();
                }
            }
            1048 => {
                // Save/Restore Cursor (equivalent to DECSC/DECRC)
                if enable {
                    self.grid.save_dec_cursor();
                } else {
                    self.grid.restore_dec_cursor();
                }
            }
            1049 => {
                // Alternate Screen Buffer (with save/restore cursor)
                // Used by vim, less, etc. to preserve main screen content
                if enable {
                    self.grid.enter_alternate_screen();
                } else {
                    self.grid.leave_alternate_screen();
                }
            }

            // === Mouse Tracking (mutually exclusive) ===
            9 | 1000 | 1002 | 1003 => {
                use super::grid::MouseMode;
                let requested = match mode {
                        9 => MouseMode::X10,
                        1000 => MouseMode::Normal,
                        1002 => MouseMode::ButtonEvent, // Report button press/release/motion with button
                        1003 => MouseMode::AnyEvent,    // Report all motion events
                        _ => unreachable!(),
                    };
                let new_mode = if enable { requested } else if self.grid.modes.mouse_mode == requested { MouseMode::None } else { self.grid.modes.mouse_mode };
                debug!(
                    "Mouse mode: ?{} {} → {:?}",
                    mode,
                    if enable { "h" } else { "l" },
                    new_mode
                );
                if self.grid.modes.mouse_mode != new_mode {
                    self.grid.last_motion_report.set(None);
                    self.grid.modes.mouse_mode = new_mode;
                }
            }
            1005 => {
                if self.grid.modes.mouse_utf8 != enable {
                    self.grid.last_motion_report.set(None);
                    self.grid.modes.mouse_utf8 = enable;
                }
            }
            1006 => {
                // SGR Extended Mouse Mode
                // Uses CSI < Pb ; Px ; Py M/m format (supports coordinates > 223)
                if self.grid.modes.mouse_sgr != enable {
                    self.grid.last_motion_report.set(None);
                    self.grid.modes.mouse_sgr = enable;
                }
            }
            1016 => {
                // SGR-Pixels Mouse Mode
                // Like 1006 but reports pixel coordinates instead of cell coordinates
                if self.grid.modes.mouse_sgr_pixels != enable {
                    self.grid.last_motion_report.set(None);
                    self.grid.modes.mouse_sgr_pixels = enable;
                }
            }

            // === Modern Extensions ===
            1004 => {
                // Focus Event Mode
                // When set, terminal sends CSI I on focus-in, CSI O on focus-out
                self.grid.modes.send_focus_events = enable;
            }
            2004 => {
                // Bracketed Paste Mode
                // Wraps pasted text with CSI 200~ and CSI 201~
                self.grid.modes.bracketed_paste = enable;
            }
            45 => self.grid.modes.reverse_wrap = enable,
            1010 => self.grid.modes.follow_output = !enable,
            1011 => self.grid.modes.inhibit_input_follow = !enable,
            1007 => self.grid.modes.alternate_scroll = enable,
            66 => self.grid.modes.application_keypad = enable,
            67 => self.grid.modes.backarrow_sends_bs = enable,
            1037 => self.grid.modes.delete_sends_del = enable,
            2031 => self.grid.modes.theme_updates = enable,
            2033 => {
                if enable && !self.grid.modes.visibility_updates {
                    self.pty_response.extend_from_slice(self.grid.visibility_report());
                }
                self.grid.modes.visibility_updates = enable;
            }
            2048 => {
                if enable && !self.grid.modes.size_updates {
                    self.pty_response.extend_from_slice(
                        self.grid.size_report(self.cell_width, self.cell_height).as_bytes());
                }
                self.grid.modes.size_updates = enable;
            }
            2026 => {
                // Synchronized Update Mode (iTerm2/Kitty extension)
                // Defers rendering until mode is disabled, reducing flicker
                self.grid.set_synchronized_update(enable);
            }
            _ => {
                trace!("Unhandled DEC private mode: {} = {}", mode, enable);
            }
        }
    }

    /// Handle SGR (Select Graphic Rendition) sequences (CSI Pm m).
    ///
    /// Controls text attributes like bold, italic, colors, etc.
    /// Multiple parameters can be combined: CSI 1;31;40 m = bold + red fg + black bg
    ///
    /// Reference: <https://en.wikipedia.org/wiki/ANSI_escape_code#SGR>
    fn handle_sgr(&mut self, params: &Params) {
        // No parameters = SGR 0 (reset all attributes)
        if params.is_empty() {
            self.grid.reset_attrs();
            return;
        }

        self.apply_sgr(params.iter());
    }

    /// LF, or a whole CRLF. With LNM set LF is also a carriage return.
    #[inline]
    pub(super) fn line_feed(&mut self, crlf: bool) {
        if crlf { self.grid.carriage_return(); }
        self.grid.linefeed();
        if self.grid.modes.linefeed_newline { self.grid.carriage_return(); }
    }

    /// Apply a complete SGR made only of short numbers and semicolons.
    /// Return its length, or 0 to leave the sequence to the VT parser.
    pub(super) fn short_sgr(&mut self, bytes: &[u8]) -> usize {
        let [0x1b, b'[', rest @ ..] = bytes else { return 0 };
        let mut params = [0u16; 16];
        let (mut index, mut digits) = (0, 0);
        for (i, &byte) in rest.iter().enumerate() {
            match byte {
                b'0'..=b'9' if digits < 3 => {
                    params[index] = params[index] * 10 + u16::from(byte - b'0');
                    digits += 1;
                }
                b';' if index + 1 < params.len() => {
                    index += 1;
                    digits = 0;
                }
                b'm' => {
                    self.apply_sgr(params[..=index].chunks(1));
                    return i + 3;
                }
                _ => return 0,
            }
        }
        0
    }

    fn apply_sgr<'p>(&mut self, mut iter: impl Iterator<Item = &'p [u16]>) {
        while let Some(param) = iter.next() {
            // Check for sub-parameters (colon-separated)
            if param.len() > 1 {
                self.handle_sgr_subparams(param);
                continue;
            }

            let code = param[0];
            match code {
                0 => self.grid.reset_attrs(),
                1 => self.grid.set_attr(CellAttrs::BOLD),
                2 => self.grid.set_attr(CellAttrs::DIM),
                3 => self.grid.set_attr(CellAttrs::ITALIC),
                4 => self.grid.set_underline_style(UnderlineStyle::Single),
                5 => self.grid.set_attr(CellAttrs::BLINK),
                7 => self.grid.set_attr(CellAttrs::INVERSE),
                8 => self.grid.set_attr(CellAttrs::HIDDEN),
                9 => self.grid.set_attr(CellAttrs::STRIKE),
                21 => self.grid.clear_attr(CellAttrs::BOLD),
                22 => {
                    self.grid.clear_attr(CellAttrs::BOLD);
                    self.grid.clear_attr(CellAttrs::DIM);
                }
                23 => self.grid.clear_attr(CellAttrs::ITALIC),
                24 => self.grid.set_underline_style(UnderlineStyle::None),
                25 => self.grid.clear_attr(CellAttrs::BLINK),
                27 => self.grid.clear_attr(CellAttrs::INVERSE),
                28 => self.grid.clear_attr(CellAttrs::HIDDEN),
                29 => self.grid.clear_attr(CellAttrs::STRIKE),
                // Foreground color (standard 8 colors)
                30..=37 => self.grid.set_fg(Color::Indexed((code - 30) as u8)),
                38 => {
                    // Extended foreground color: 38;5;n (256 color) or 38;2;r;g;b (True Color)
                    if let Some(color) = self.parse_extended_color(&mut iter) {
                        self.grid.set_fg(color);
                    }
                }
                39 => self.grid.set_fg(Color::Default),
                // Background color (standard 8 colors)
                40..=47 => self.grid.set_bg(Color::Indexed((code - 40) as u8)),
                48 => {
                    // Extended background color: 48;5;n (256 color) or 48;2;r;g;b (True Color)
                    if let Some(color) = self.parse_extended_color(&mut iter) {
                        self.grid.set_bg(color);
                    }
                }
                49 => self.grid.set_bg(Color::Default),
                // Overline
                53 => self.grid.set_attr(CellAttrs::OVERLINE),
                55 => self.grid.clear_attr(CellAttrs::OVERLINE),
                // Underline color
                58 => {
                    // Extended underline color: 58;5;n (256 color) or 58;2;r;g;b (True Color)
                    if let Some(color) = self.parse_extended_color(&mut iter) {
                        self.grid.set_underline_color(color);
                    }
                }
                59 => self.grid.reset_underline_color(),
                // Foreground color (bright 8 colors)
                90..=97 => self.grid.set_fg(Color::Indexed((code - 90 + 8) as u8)),
                // Background color (bright 8 colors)
                100..=107 => self.grid.set_bg(Color::Indexed((code - 100 + 8) as u8)),
                _ => {
                    trace!("Unhandled SGR: {}", code);
                }
            }
        }
    }

    /// Parse extended color (semicolon-separated)
    /// Format: 38;5;n or 38;2;r;g;b
    fn parse_extended_color<'p>(
        &self,
        iter: &mut impl Iterator<Item = &'p [u16]>,
    ) -> Option<Color> {
        let mode = iter.next()?.first().copied()?;
        match mode {
            5 => {
                // 256 colors: 38;5;n
                // Out-of-range values are ignored (xterm)
                let idx = iter.next()?.first().copied()?;
                Some(Color::Indexed(u8::try_from(idx).ok()?))
            }
            2 => {
                // True Color: 38;2;r;g;b. Take all three before checking the
                // range so the rest are not read as SGR codes.
                let mut channel = || iter.next().and_then(|p| p.first().copied());
                let (r, g, b) = (channel()?, channel()?, channel()?);
                Some(Color::Rgb(u8::try_from(r).ok()?, u8::try_from(g).ok()?, u8::try_from(b).ok()?))
            }
            _ => None,
        }
    }

    /// Handle sub-parameters (colon-separated)
    /// Examples: 38:2:r:g:b (SGR True Color, colon format)
    ///           4:3 (curly underline)
    fn handle_sgr_subparams(&mut self, subparams: &[u16]) {
        if subparams.is_empty() {
            return;
        }

        match subparams[0] {
            4 => {
                // Underline style: 4:x (CSI 4:x m)
                let style = subparams.get(1).copied().unwrap_or(1);
                let underline_style = match style {
                    0 => UnderlineStyle::None,
                    1 => UnderlineStyle::Single,
                    2 => UnderlineStyle::Double,
                    3 => UnderlineStyle::Curly,
                    4 => UnderlineStyle::Dotted,
                    5 => UnderlineStyle::Dashed,
                    _ => UnderlineStyle::Single, // Unknown style falls back to single
                };
                self.grid.set_underline_style(underline_style);
            }
            38 => {
                // Foreground color
                if let Some(color) = self.parse_colon_color(subparams) {
                    self.grid.set_fg(color);
                }
            }
            48 => {
                // Background color
                if let Some(color) = self.parse_colon_color(subparams) {
                    self.grid.set_bg(color);
                }
            }
            58 => {
                // Underline color: 58:2:r:g:b or 58:5:n
                if let Some(color) = self.parse_colon_color(subparams) {
                    self.grid.set_underline_color(color);
                }
            }
            _ => {
                trace!("Unhandled SGR sub-parameters: {:?}", subparams);
            }
        }
    }

    /// Parse colon-separated color
    /// Format: 38:5:n or 38:2:r:g:b (also supports 38:2:colorspace:r:g:b)
    fn parse_colon_color(&self, subparams: &[u16]) -> Option<Color> {
        let byte = |i: usize| subparams.get(i).and_then(|&v| u8::try_from(v).ok());
        match *subparams.get(1)? {
            // 256 colors: 38:5:n (out-of-range values are ignored)
            5 => Some(Color::Indexed(byte(2)?)),
            // True Color: 38:2:colorspace:r:g:b, or 38:2:r:g:b
            2 if subparams.len() >= 6 => Some(Color::Rgb(byte(3)?, byte(4)?, byte(5)?)),
            2 if subparams.len() == 5 => Some(Color::Rgb(byte(2)?, byte(3)?, byte(4)?)),
            _ => None,
        }
    }

    /// OSC 52 (clipboard): `52 ; Pc ; data`. `?` queries, base64 sets, and
    /// anything else clears the selection (xterm).
    fn handle_osc_52(&mut self, params: &[&[u8]]) {
        // Max payload size (10MB base64 = ~7.5MB decoded)
        const MAX_OSC52_PAYLOAD: usize = 10 * 1024 * 1024;

        if params.len() < 3 {
            return;
        }
        let data = params[2];
        if data.len() > MAX_OSC52_PAYLOAD {
            warn!("OSC 52: payload too large ({} bytes), ignoring", data.len());
            return;
        }
        trace!("OSC 52: data len={}", data.len());

        if data == b"?" {
            if !self.clipboard.can_reply_to_read(self.allow_clipboard_read, self.pty.foreground_group()) {
                return;
            }
            let Ok(text) = self.clipboard.read() else {
                return;
            };
            // Echo the selections the client asked about (xterm default:
            // s 0), keeping only valid selection names.
            let selection: String = match params[1] {
                [] => "s0".into(),
                pc => pc.iter().filter(|b| b"cpqs01234567".contains(b)).map(|&b| b as char).collect(),
            };
            self.pty_response.extend_from_slice(b"\x1b]52;");
            self.pty_response.extend_from_slice(selection.as_bytes());
            self.pty_response.push(b';');
            base64_simd::STANDARD.encode_append(text.as_bytes(), self.pty_response);
            self.pty_response.extend_from_slice(self.osc_st.as_bytes());
        } else {
            // Data that is not base64 clears the selection (xterm). Valid
            // base64 that is not UTF-8 is ignored: the clipboard holds text.
            let text = match base64_decode(data) {
                Some(decoded) => match String::from_utf8(decoded) {
                    Ok(text) => text,
                    Err(_) => return,
                },
                None => String::new(),
            };
            if let Err(e) = self.clipboard.set(text) {
                warn!("Clipboard set failed: {e}");
            }
        }
    }

    /// Only file URLs use percent encoding. Shells also send literal paths.
    fn handle_osc_7(&mut self, params: &[&[u8]]) {
        let uri = osc_rest(params, 1);
        if uri.starts_with(b"/") || uri.is_empty() || uri.get(1) == Some(&b':') {
            self.report_absolute_directory(&uri);
            return;
        }
        let Some(colon) = memchr::memchr(b':', &uri) else { return };
        let scheme = &uri[..colon];
        let Some(rest) = uri[colon..].strip_prefix(b"://") else { return };
        if scheme.eq_ignore_ascii_case(b"file") {
            let path = &rest[..memchr::memchr2(b'?', b'#', rest).unwrap_or(rest.len())];
            if let Some(pos) = memchr::memchr(b'/', path) {
                let path = &path[pos..];
                if path.contains(&b'%') {
                    self.report_directory(&percent_decode(path));
                } else {
                    self.report_directory(path);
                }
            }
        } else if scheme.eq_ignore_ascii_case(b"kitty-shell-cwd") {
            if let Some(pos) = memchr::memchr(b'/', rest) {
                self.report_directory(&rest[pos..]);
            }
        }
    }

    fn report_absolute_directory(&mut self, path: &[u8]) {
        let drive = matches!(path, [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic());
        if path.is_empty() || drive || path.starts_with(b"/") {
            self.report_directory(path);
        }
    }

    fn report_directory(&mut self, path: &[u8]) {
        // Display/copy metadata only. Never use a remote report for chdir.
        *self.current_dir = std::str::from_utf8(path).ok()
            .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
            .map(str::to_owned);
    }

    /// OSC 8 (hyperlink): `8 ; params ; URI`. The URI may contain `;`.
    fn handle_osc_8(&mut self, params: &[&[u8]]) {
        self.grid.set_hyperlink(params.get(1).copied().unwrap_or_default(), &osc_rest(params, 2));
    }

    fn handle_pointer_shape(&mut self, spec: &[u8]) {
        use super::pointer_shape::PointerShape;
        let screen = self.grid.is_alternate_screen() as usize;
        let stack = &mut self.grid.pointers[screen];
        if let Some(names) = spec.strip_prefix(b"?") {
            self.pty_response.extend_from_slice(b"\x1b]22;");
            for (i, name) in names.split(|&b| b == b',').enumerate() {
                if i != 0 { self.pty_response.push(b','); }
                let result = match name {
                    b"__current__" => stack.last().copied().map_or("0", PointerShape::name),
                    b"__default__" | b"__grabbed__" => PointerShape::default().name(),
                    _ if PointerShape::parse(name).is_some() => "1",
                    _ => "0",
                };
                self.pty_response.extend_from_slice(result.as_bytes());
            }
            self.pty_response.extend_from_slice(self.osc_st.as_bytes());
        } else if spec.starts_with(b"<") {
            stack.pop();
        } else if let Some(names) = spec.strip_prefix(b">") {
            for shape in names.split(|&b| b == b',').filter_map(PointerShape::parse) {
                if stack.len() == 16 { stack.remove(0); }
                stack.push(shape);
            }
        } else {
            let name = spec.strip_prefix(b"=").unwrap_or(spec);
            if name.is_empty() {
                stack.clear();
            } else if let Some(shape) = PointerShape::parse(name) {
                stack.pop();
                stack.push(shape);
            }
        }
    }

    pub(super) fn dispatch_osc_bytes(&mut self, data: &[u8], bell: bool) {
        if let Some(rest) = data.strip_prefix(b"52;") {
            // OSC 52 consumes only the selection and first data field. Avoid
            // allocating a parameter vector proportional to the separator count.
            if let Some(split) = memchr::memchr(b';', rest) {
                let data = &rest[split + 1..];
                let end = memchr::memchr(b';', data).unwrap_or(data.len());
                self.osc_dispatch(&[b"52", &rest[..split], &data[..end]], bell);
            } else {
                self.osc_dispatch(&[b"52", rest], bell);
            }
        } else if let Some(rest) = data.strip_prefix(b"777;notify;") {
            if let Some(split) = memchr::memchr(b';', rest) {
                self.osc_dispatch(&[b"777", b"notify", &rest[..split], &rest[split + 1..]], bell);
            }
        } else if let Some((fields, count)) = super::osc_text_fields(data) {
            self.osc_dispatch(&fields[..count], bell);
        } else {
            let params: Vec<_> = data.split(|b| *b == b';').collect();
            self.osc_dispatch(&params, bell);
        }
    }

    fn xterm_palette(&mut self, action: char, params: &Params) {
        let grid = &mut self.grid;
        let mut restore = None;
        for p in params.iter() {
            let [slot] = *p else { continue };
            let slot = usize::from(slot);
            if slot > PALETTE_STACK_LIMIT { continue; }
            // A numbered save or restore does not move the stack pointer.
            if action == 'P' {
                let index = if slot == 0 {
                    if grid.palette_depth == PALETTE_STACK_LIMIT { continue; }
                    grid.palette_depth += 1;
                    grid.palette_depth - 1
                } else { slot - 1 };
                if grid.xterm_palettes.len() <= index {
                    grid.xterm_palettes.resize(index + 1, None);
                }
                grid.xterm_palettes[index] = Some((grid.colors, grid.custom_palette));
            } else {
                let index = if slot == 0 {
                    if grid.palette_depth == 0 { continue; }
                    grid.palette_depth -= 1;
                    grid.palette_depth
                } else { slot - 1 };
                if let Some(Some(saved)) = grid.xterm_palettes.get(index) {
                    restore = Some(*saved);
                }
            }
        }
        if let Some(saved) = restore {
            let before = (grid.colors, grid.custom_palette);
            let theme = grid.theme_report();
            (grid.colors, grid.custom_palette) = saved;
            self.finish_palette_change(before, theme);
        }
    }

    fn handle_color_control(&mut self, params: &[&[u8]]) {
        let grid = &mut self.grid;
        let before = (grid.colors, grid.custom_palette);
        let theme = grid.theme_report();
        match params[0] {
            b"30001" => {
                if grid.color_stack.len() == 16 {
                    grid.color_stack.pop_front();
                }
                grid.color_stack.push_back(before);
                return;
            }
            b"30101" => {
                let Some(saved) = grid.color_stack.pop_back() else { return };
                (grid.colors, grid.custom_palette) = saved;
            }
            _ => {
                use std::fmt::Write;
                let mut reply = String::new();
                for field in &params[1..] {
                    let mut parts = field.splitn(2, |&b| b == b'=');
                    let name = parts.next().unwrap_or_default();
                    let value = parts.next();
                    let index = std::str::from_utf8(name).ok()
                        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                        .and_then(|s| s.parse::<u8>().ok());
                    let (slot, current) = match name {
                        b"foreground" => (&mut grid.colors.fg, grid.default_colors.fg),
                        b"background" => (&mut grid.colors.bg, grid.default_colors.bg),
                        b"selection_background" => (&mut grid.colors.selection_bg, grid.default_colors.selection_bg),
                        b"selection_foreground" => (&mut grid.colors.selection_fg, grid.colors.fg.unwrap_or(grid.default_colors.fg)),
                        b"cursor" => (&mut grid.colors.cursor, grid.default_colors.cursor),
                        _ => {
                            let Some(i) = index else {
                                if value == Some(b"?") {
                                    let key = base64_simd::STANDARD.encode_to_string(name);
                                    let _ = write!(reply, ";unknown={}", key.trim_end_matches('='));
                                }
                                continue;
                            };
                            let rgb = grid.get_palette_color(i);
                            (&mut grid.custom_palette[i as usize], rgb)
                        }
                    };
                    match value {
                        Some(b"?") => {
                            let (r, g, b) = slot.unwrap_or(current);
                            let key = std::str::from_utf8(name).unwrap_or_default();
                            let _ = write!(reply, ";{key}=rgb:{r:02x}/{g:02x}/{b:02x}");
                        }
                        None | Some(b"") => *slot = None,
                        Some(spec) => {
                            if let Some(rgb) = parse_osc_color(spec) {
                                *slot = Some(rgb);
                            }
                        }
                    }
                }
                if !reply.is_empty() {
                    self.pty_response.extend_from_slice(b"\x1b]21");
                    self.pty_response.extend_from_slice(reply.as_bytes());
                    self.pty_response.extend_from_slice(self.osc_st.as_bytes());
                }
            }
        }
        self.finish_palette_change(before, theme);
    }

    fn finish_palette_change(&mut self, before: super::grid::PaletteSnapshot, theme: &[u8]) {
        let grid = &mut self.grid;
        if before.0.fg != grid.colors.fg || before.0.bg != grid.colors.bg
            || before.0.cursor != grid.colors.cursor || before.1 != grid.custom_palette
        {
            if grid.modes.theme_updates && theme != grid.theme_report() {
                self.pty_response.extend_from_slice(grid.theme_report());
            }
            grid.palette_changed = true;
            grid.output_changed = true;
            grid.mark_all_dirty();
        }
    }

    /// OSC 10/11/12 (foreground, background, cursor color). As in xterm,
    /// each further parameter applies to the next color: `10;?;?` queries
    /// the foreground and the background.
    fn handle_dynamic_colors(&mut self, params: &[&[u8]]) {
        let first: u8 = std::str::from_utf8(params[0]).ok().and_then(|c| c.parse().ok()).unwrap_or(10);
        // rxvt aliases address only one color and retain their own reply number.
        let slots = match first {
            39 => 10..=10,
            49 => 11..=11,
            _ => first..=12,
        };
        for (slot, &spec) in slots.zip(&params[1..]) {
            if spec == b"?" {
                let (r, g, b) = match slot {
                    10 => self.grid.colors.fg.unwrap_or(self.grid.default_colors.fg),
                    11 => self.grid.colors.bg.unwrap_or(self.grid.default_colors.bg),
                    _ => self.grid.colors.cursor.unwrap_or(self.grid.default_colors.cursor),
                };
                let report = if matches!(first, 39 | 49) { first } else { slot };
                let response = format!("\x1b]{report};{}{}", x11_rgb(r, g, b), self.osc_st);
                self.pty_response.extend_from_slice(response.as_bytes());
            } else if let Some(rgb) = parse_osc_color(spec) {
                self.set_dynamic_color(slot, Some(rgb));
            }
        }
    }

    /// Set (or with None reset) dynamic color 10, 11 or 12
    fn set_dynamic_color(&mut self, slot: u8, rgb: Option<(u8, u8, u8)>) {
        let before = self.grid.theme_report();
        let color = match slot {
            10 => &mut self.grid.colors.fg,
            11 => &mut self.grid.colors.bg,
            12 => &mut self.grid.colors.cursor,
            _ => return,
        };
        if *color != rgb {
            *color = rgb;
            if self.grid.modes.theme_updates && before != self.grid.theme_report() {
                self.pty_response.extend_from_slice(self.grid.theme_report());
            }
            self.grid.palette_changed = true;
            self.grid.output_changed = true;
            self.grid.mark_all_dirty();
        }
    }

    /// First row of the command line, as shown after the prompt
    fn typed_command(&mut self) -> Option<String> {
        let (row, col) = self.grid.shell.input.take()?;
        let oldest = self.grid.scrollback_total() - self.grid.scrollback_len() as u64;
        let index = usize::try_from(row.checked_sub(oldest)?).ok()?;
        if index >= self.grid.scrollback_len() + self.grid.rows() { return None; }
        let (mut line, mut columns) = (String::new(), Vec::new());
        self.grid.search_line(index, &mut line, &mut columns);
        let start = columns.partition_point(|&(start, _)| usize::from(start) < col);
        let end = line.trim_end().len();
        // Text set apart at the right edge is a second prompt.
        if end > start && usize::from(columns[end - 1].1) + 2 >= self.grid.cols() {
            if let Some(gap) = line[start..end].rfind("   ") { line.truncate(start + gap); }
        }
        Some(line.split_off(start))
    }

    /// OSC 133 - Shell Integration (iTerm2/FinalTerm compatible)
    fn handle_osc_133(&mut self, params: &[&[u8]]) {
        if params.len() < 2 {
            return;
        }

        if self.grid.is_alternate_screen() { return; }
        let position = (self.grid.scrollback_total() + self.grid.cursor_row as u64, self.grid.cursor_col);
        let marker = std::str::from_utf8(params[1]).unwrap_or("");
        match marker {
            "L" => {
                // Column zero after a soft wrap still belongs to the preceding
                // logical line. A pending wrap also needs exactly one CR/LF.
                let line = self.grid.scrollback_len() + self.grid.cursor_row;
                if self.grid.cursor_col != 0 || (line > 0 && self.grid.line_wrapped(line - 1)) {
                    let cursor = (self.grid.cursor_row, self.grid.cursor_col);
                    self.grid.carriage_return();
                    self.grid.linefeed();
                    self.grid.output_changed |= self.grid.synchronized_update() && self.grid.cursor_visible()
                        && cursor != (self.grid.cursor_row, self.grid.cursor_col);
                }
            }
            // The prompt of a continued line belongs to the first one.
            "A" if params[2..].contains(&&b"k=s"[..]) => {}
            "A" => {
                // Prompt started (fresh line)
                trace!("Shell integration: prompt started");
                if self.grid.shell.output[1].is_none() { self.grid.shell.output[0] = None; }
                self.grid.mark_prompt();
                let option = |name: &[u8]| params[2..].contains(&name);
                self.grid.shell.input = None;
                self.grid.shell.click = Some(if option(b"click_events=1") {
                    super::grid::PromptClick::Event { relative: false }
                } else if option(b"click_events=2") {
                    super::grid::PromptClick::Event { relative: true }
                } else {
                    super::grid::PromptClick::Arrows
                });
                let prompt = self.grid.shell.pending_prompt;
                self.grid.shell.commands.retain(|cmd| Some(cmd[0]) != prompt);
            }
            "B" => {
                // Prompt ended, command input starts
                trace!("Shell integration: prompt ended, command input starts");
                self.grid.shell.input = Some(position);
            }
            "C" => {
                // Command started (user pressed enter)
                trace!("Shell integration: command execution started");
                let reported = params[2..].iter().find_map(|param| param.strip_prefix(b"cmdline_url="))
                    .and_then(|url| String::from_utf8(percent_decode(url)).ok());
                let typed = self.typed_command();
                let command = reported.or(typed).unwrap_or_default();
                self.grid.shell.click = None;
                let command = command.lines().next().unwrap_or_default().trim()
                    .chars().filter(|c| !c.is_control()).take(200).collect();
                self.grid.shell.running = Some((command, std::time::Instant::now()));
                self.grid.shell.output = [Some(position), None];
                self.grid.shell.command_row = Some(self.grid.cursor_row);
            }
            "D" => {
                // Command finished: D or D;exit_code
                let exit_code = if params.len() > 2 {
                    std::str::from_utf8(params[2])
                        .ok()
                        .and_then(|s| s.parse::<i32>().ok())
                } else {
                    None
                };
                trace!(
                    "Shell integration: command finished, exit_code={:?}",
                    exit_code
                );
                if self.grid.shell.output[0].is_some() && self.grid.shell.output[1].is_none() {
                    let shell = &mut self.grid.shell;
                    shell.output[1] = Some(position);
                    if let (Some(prompt), Some(start)) = (shell.pending_prompt.take(), shell.output[0]) {
                        if prompt <= start && start <= position {
                            if shell.commands.len() == 256 { shell.commands.pop_front(); }
                            shell.commands.push_back([prompt, start, position]);
                        }
                    }
                }
                self.grid.shell.last_exit_code = exit_code;
                if let Some((command, start)) = self.grid.shell.running.take() {
                    let time = start.elapsed();
                    let finished = &mut self.grid.shell.finished;
                    if self.grid.report_commands.is_some_and(|least| time >= least) && finished.len() < 32 {
                        finished.push(super::grid::FinishedCommand { command, time, exit_code });
                    }
                }
                self.grid.shell.command_row = None;
            }
            _ => {
                trace!("Unhandled OSC 133: marker={}", marker);
            }
        }
    }

    /// OSC 0/1/2 (icon name and window title). The title is everything
    /// after the first `;`. OSC 1 sets only the icon name, which bcon has
    /// no use for.
    fn handle_osc_title(&mut self, params: &[&[u8]]) {
        if params.len() < 2 || params[0] == b"1" {
            return;
        }
        let title = String::from_utf8_lossy(&osc_rest(params, 1)).into_owned();
        // The main loop invalidates the tab bar only when the title is visible.
        self.grid.window_title = Some(title);
        trace!("OSC title updated");
    }

    /// OSC 4 (color palette) handler
    /// Format: ESC ] 4 ; index ; color ST (set)
    /// Format: ESC ] 4 ; index ; ? ST (query)
    fn handle_osc_4(&mut self, params: &[&[u8]]) {
        // OSC 4 can have multiple index;color pairs: ESC]4;idx1;color1;idx2;color2 ST
        // vte splits on ';', so params = ["4", idx1, color1, idx2, color2, ...]
        if params.len() < 3 {
            return;
        }

        let mut i = 1;
        while i + 1 < params.len() {
            let index_str = std::str::from_utf8(params[i]).unwrap_or("");
            let index: u8 = match index_str.parse::<u16>() {
                Ok(v) if v < 256 => v as u8,
                _ => {
                    i += 2;
                    continue;
                }
            };

            let data = params[i + 1];
            if data == b"?" {
                // Query: respond with current color
                let (r, g, b) = self.grid.get_palette_color(index);
                let response = format!("\x1b]4;{index};{}{}", x11_rgb(r, g, b), self.osc_st);
                self.pty_response.extend_from_slice(response.as_bytes());
            } else {
                // Set: parse color value
                if let Some((r, g, b)) = parse_osc_color(data) {
                    self.grid.set_palette_color(index, r, g, b);
                    trace!("OSC 4: palette[{}] = ({},{},{})", index, r, g, b);
                } else {
                    trace!(
                        "OSC 4: failed to parse color for palette[{}]: {:?}",
                        index,
                        std::str::from_utf8(data)
                    );
                }
            }
            i += 2;
        }
    }

    /// OSC 104 (reset palette colors): `104` resets all, `104;i;j;...`
    /// resets the listed ones.
    fn handle_osc_104(&mut self, params: &[&[u8]]) {
        let indices = &params[1..];
        if indices.iter().all(|p| p.is_empty()) {
            self.grid.reset_palette_color(None);
            return;
        }
        for index in indices {
            if let Some(idx) = std::str::from_utf8(index).ok().and_then(|i| i.parse::<u8>().ok()) {
                self.grid.reset_palette_color(Some(idx));
            }
        }
    }

    // VTE termprops use ST only. Keep the hint and value independent, and
    // compare just the final visible result of the whole OSC transaction.
    fn vte_progress(&mut self, fields: &[&[u8]]) {
        let before = self.progress.visible();
        let mut query = false;
        for &field in fields {
            if matches!(field, b"vte." | b"vte.progress.") {
                *self.progress = Default::default();
                continue;
            }
            let mut pair = field.splitn(2, |&b| b == b'=');
            let name = pair.next().unwrap();
            let value = pair.next();
            if value.is_none() && name.ends_with(b"?") && !name[..name.len() - 1].contains(&b'?') {
                query = true;
                continue;
            }
            let number = || value.filter(|s| s.iter().all(u8::is_ascii_digit))
                .and_then(|s| std::str::from_utf8(s).ok()?.parse::<u8>().ok());
            match name {
                b"vte.progress.hint" => self.progress.state = number().filter(|&n| n <= 4).unwrap_or(0),
                b"vte.progress.value" => self.progress.percent = number().filter(|&n| n <= 100),
                _ => {}
            }
        }
        self.grid.output_changed |= before != self.progress.visible();
        if query {
            // Acknowledge once without exposing property values.
            self.pty_response.extend_from_slice(b"\x1b]666\x1b\\");
        }
    }

    /// OSC 9 (iTerm2 notification / ConEmu progress) handler
    /// Note: vte crate splits on ';', so params are already separated:
    ///   OSC 9 ; message ST          → params = ["9", "message"]
    ///   OSC 9 ; 4 ; state ; pct ST  → params = ["9", "4", "state", "pct"]
    ///   OSC 9 ; 4 ST                → params = ["9", "4"]
    fn handle_osc_9(&mut self, params: &[&[u8]]) {
        if params.len() < 2 {
            return;
        }

        let first = std::str::from_utf8(params[1]).unwrap_or("");

        // ConEmu working directory. Keep literal semicolons inside the path.
        if first == "9" && params.len() >= 3 {
            let path = osc_rest(params, 2);
            let value = path.strip_prefix(b"\"").and_then(|p| p.strip_suffix(b"\"")).unwrap_or(&path);
            self.report_absolute_directory(value);
            return;
        }

        // ConEmu subcommands require the second separator. A lone "4"
        // is an iTerm2 notification, not a progress reset.
        if params.len() >= 3 {
            match first {
                "4" => {
                    let [state @ b'0'..=b'4'] = params[2] else { return };
                    let state = *state - b'0';
                    let percent = match state {
                        0 => None,
                        3 => Some(0),
                        _ => Some(params.get(3).and_then(|p| std::str::from_utf8(p).ok())
                            .and_then(|s| s.parse::<u8>().ok()).unwrap_or(0).min(100)),
                    };
                    let progress = NotificationProgress { state, percent };
                    self.grid.output_changed |= self.progress.visible() != progress.visible();
                    *self.progress = progress;
                    return;
                }
                "1" | "2" | "3" | "5" | "6" | "7" | "8" | "10" | "11" | "12" => return,
                _ => {}
            }
        }
        self.simple_notification(&osc_rest(params, 1), b"");
    }

    fn simple_notification(&mut self, title: &[u8], body: &[u8]) {
        self.push_notification(Notification {
            live: None,
            id: None,
            title: String::from_utf8_lossy(title).into_owned(),
            body: String::from_utf8_lossy(body).into_owned(),
            urgency: 1,
            timestamp: std::time::Instant::now(),
        });
    }

    /// OSC 99 (Kitty desktop notifications): `99 ; metadata ; payload`.
    /// Metadata is colon-separated key=value pairs. Chunks sent with d=0
    /// are concatenated per payload type until a chunk with d=1 (the
    /// default); e=1 means the payload is base64; p=close closes.
    fn handle_osc_99(&mut self, params: &[&[u8]]) {
        if params.len() < 2 {
            return;
        }
        let meta_str = String::from_utf8_lossy(params[1]);
        let mut id = None;
        let mut done = true;
        let mut payload_type = "title";
        let mut urgency: Option<u8> = None;
        let mut base64 = false;
        for kv in meta_str.split(':') {
            if let Some((key, value)) = kv.split_once('=') {
                match key {
                    "i" if !value.is_empty() && value.len() <= 512 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_+.".contains(&b)) => {
                        id = Some(value);
                    }
                    "d" => done = value != "0",
                    "p" => payload_type = value,
                    "u" => urgency = value.parse().ok().map(|u: u8| u.min(2)),
                    "e" => base64 = value == "1",
                    _ => {}
                }
            }
        }

        match payload_type {
            "?" => {
                // Report capabilities: i=<id>:p=? ; supported keys
                let response = format!(
                    "\x1b]99;i={}:p=?;p=title,body,close:a=focus:o=always:u=0,1,2{}",
                    id.unwrap_or(""),
                    self.osc_st
                );
                self.pty_response.extend_from_slice(response.as_bytes());
                return;
            }
            "close" => {
                if let Some(close_id) = id {
                    self.pending_notifications.remove(close_id);
                    self.retire_notification(close_id);
                }
                return;
            }
            _ => {}
        }

        // Anonymous messages cannot be continued. Keep queries and close
        // requests working while notifications are disabled.
        if !*self.notifications_enabled || (id.is_none() && !done) {
            return;
        }
        let mut raw = osc_rest(params, 2);
        if base64 {
            let Some(decoded) = base64_decode(&raw) else { return };
            raw = decoded.into();
        }

        let mut pending = id.and_then(|key| self.pending_notifications.remove(key))
            .unwrap_or_else(|| PendingNotification {
                message: Notification {
                    live: None,
                    id: None,
                    title: String::new(),
                    body: String::new(),
                    urgency: 1,
                    timestamp: std::time::Instant::now(),
                },
                title_full: false,
                body_full: false,
            });
        let field = match payload_type {
            "title" if !pending.title_full => Some((&mut pending.message.title, &mut pending.title_full)),
            "body" if !pending.body_full => Some((&mut pending.message.body, &mut pending.body_full)),
            _ => None,
        };
        if let Some((field, full)) = field {
            const MAX_TEXT: usize = 64 * 1024;
            let payload = String::from_utf8_lossy(&raw);
            let room = MAX_TEXT - field.len();
            *full = payload.len() >= room;
            let mut end = payload.len().min(room);
            while !payload.is_char_boundary(end) { end -= 1; }
            field.push_str(&payload[..end]);
        }
        if let Some(u) = urgency {
            pending.message.urgency = u;
        }
        if !done {
            if let Some(key) = id { self.store_pending_notification(key, pending); }
            return;
        }
        let mut notif = pending.message;
        if let Some(key) = id {
            notif.id = Some(key.to_owned());
            notif.live = Some(Arc::new(()));
        }
        if notif.title.is_empty() {
            if notif.body.is_empty() {
                return;
            }
            notif.title = std::mem::take(&mut notif.body);
        }
        debug!("OSC 99 notification received");
        self.push_notification(notif);
    }

    fn store_pending_notification(&mut self, id: &str, notif: PendingNotification) {
        const MAX_PENDING: usize = 32;
        if self.pending_notifications.len() >= MAX_PENDING {
            let oldest = self.pending_notifications.iter()
                .min_by_key(|(_, v)| v.message.timestamp).map(|(k, _)| k.clone());
            if let Some(key) = oldest {
                self.pending_notifications.remove(&key);
            }
        }
        self.pending_notifications.insert(id.to_owned(), notif);
        debug!("OSC 99 pending notification updated");
    }

    fn retire_notification(&mut self, id: &str) {
        if let Some(old) = self.notifications.iter_mut().rev().find(|n| n.id.as_deref() == Some(id)) {
            old.live = None;
        }
    }

    /// Push a notification to the history list (capped at MAX_NOTIFICATIONS)
    fn push_notification(&mut self, notif: Notification) {
        if !*self.notifications_enabled {
            return;
        }
        self.grid.output_changed = true;
        if let Some(id) = &notif.id { self.retire_notification(id); }
        self.notifications.push_back(notif);
        *self.notification_seq += 1;
        if self.notifications.len() > super::MAX_NOTIFICATIONS {
            self.notifications.pop_front();
        }
    }

    /// XTGETTCAP (DCS + q) handler
    /// Query: DCS + q Pt ST (Pt is hex-encoded capability name, ; separated)
    /// Response: DCS 1 + r Pt = Pv ST (capability exists) or DCS 0 + r Pt ST (not found)
    pub(super) fn handle_xtgettcap(&mut self, buffer: &[u8]) {
        // Only validated capability names may be echoed to the PTY.
        if !buffer.split(|&b| b == b';').all(|name| {
            name.len() % 2 == 0 && name.iter().all(u8::is_ascii_hexdigit)
        }) {
            return;
        }
        let query_str = String::from_utf8_lossy(buffer);
        trace!("XTGETTCAP: query={}", query_str);

        let mut response = Vec::new();

        // Multiple queries are separated by ;
        for hex_cap in query_str.split(';') {
            if hex_cap.is_empty() {
                continue;
            }

            // Hex decode to get capability name
            let cap_name = hex_decode(hex_cap.as_bytes());
            let cap_str = String::from_utf8_lossy(&cap_name);
            trace!("XTGETTCAP: capability={}", cap_str);

            // Get capability response value
            if let Some(value) = self.get_termcap_value(&cap_str) {
                // Capability exists: DCS 1 + r Pt = Pv ST
                response.extend_from_slice(b"\x1bP1+r");
                response.extend_from_slice(hex_cap.as_bytes());
                response.push(b'=');
                response.extend_from_slice(&hex_encode(value.as_bytes()));
                response.extend_from_slice(b"\x1b\\");
            } else {
                // Capability not found: DCS 0 + r Pt ST
                response.extend_from_slice(b"\x1bP0+r");
                response.extend_from_slice(hex_cap.as_bytes());
                response.extend_from_slice(b"\x1b\\");
            }
        }

        if !response.is_empty() {
            trace!("XTGETTCAP: sending {} bytes response", response.len());
            self.pty_response.extend_from_slice(&response);
        }
    }

    /// DECRQSS (DCS $ q) handler
    /// Query: DCS $ q Pt ST (Pt is the setting to query)
    /// Response: DCS Ps $ r Pt ST (Ps=1 valid, Ps=0 invalid)
    pub(super) fn handle_decrqss(&mut self, buffer: &[u8]) {
        let query = std::str::from_utf8(buffer).unwrap_or("");
        trace!("DECRQSS: query={:?}", query);

        let response = match query {
            // SGR (Select Graphic Rendition)
            "m" => {
                Some(format!("\x1bP1$r{}m\x1b\\", self.grid.pen_sgr()))
            }
            ">4m" => Some(format!("\x1bP1$r>4;{}m\x1b\\", self.grid.modify_other_keys())),
            "*x" => Some(format!("\x1bP1$r{}*x\x1b\\", self.grid.attribute_extent)),
            "*|" => Some(format!("\x1bP1$r{}*|\x1b\\", self.grid.rows())),
            // DECSTBM (scroll region)
            "r" => {
                let (top, bottom) = self.grid.scroll_region_1based();
                Some(format!("\x1bP1$r{};{}r\x1b\\", top, bottom))
            }
            "\"q" => Some(format!("\x1bP1$r{}\"q\x1b\\", if self.grid.protected() { 1 } else { 2 })),
            // DECSCUSR (cursor style)
            " q" => {
                let style_code = match (self.grid.cursor.style, self.grid.cursor.blink) {
                    (CursorStyle::Block, true) => 1,
                    (CursorStyle::Block, false) => 2,
                    (CursorStyle::Underline, true) => 3,
                    (CursorStyle::Underline, false) => 4,
                    (CursorStyle::Bar, true) => 5,
                    (CursorStyle::Bar, false) => 6,
                };
                Some(format!("\x1bP1$r{} q\x1b\\", style_code))
            }
            _ => {
                // Not recognized
                trace!("DECRQSS: unknown setting {:?}", query);
                Some(format!("\x1bP0$r\x1b\\"))
            }
        };

        if let Some(resp) = response {
            self.pty_response.extend_from_slice(resp.as_bytes());
        }
    }

    /// Return termcap/terminfo capability value
    fn get_termcap_value(&self, cap: &str) -> Option<String> {
        match cap {
            // Terminal name
            "TN" => Some("bcon".to_string()),
            // True color support (RGB)
            "RGB" => Some("1".to_string()),
            // Tc (tmux-style true color flag)
            "Tc" => Some("".to_string()),
            // Number of colors
            "Co" | "colors" => Some("256".to_string()),
            // Sixel support
            "sixel" => Some("1".to_string()),
            // Set underline style (kitty extension)
            "Smulx" => Some("\x1b[4:%p1%dm".to_string()),
            // Set underline color
            "Setulc" => Some("\x1b[58:2::%p1%{65536}%/%d:%p1%{256}%/%{255}%&%d:%p1%{255}%&%dm".to_string()),
            // Cursor style (DECSCUSR)
            "Ss" => Some("\x1b[%p1%d q".to_string()),
            // Reset cursor style
            "Se" => Some("\x1b[2 q".to_string()),
            // OSC 52 clipboard (Ms = set selection)
            "Ms" => Some("\x1b]52;%p1%s;%p2%s\x1b\\".to_string()),
            // Bracketed paste
            "BE" => Some("\x1b[?2004h".to_string()),
            "BD" => Some("\x1b[?2004l".to_string()),
            "PS" => Some("\x1b[200~".to_string()),
            "PE" => Some("\x1b[201~".to_string()),
            // Synchronized output (CSI ? 2026 h/l)
            "Sync" => Some("\x1b[?2026%?%p1%{1}%-%tl%eh%;".to_string()),
            // Focus events (CSI ? 1004 h/l)
            "focus" => Some("".to_string()),
            // Kitty keyboard protocol version
            "fullkbd" => Some("1".to_string()),
            key if key.starts_with('k') => crate::input::evdev::navigation_capability(key),
            // Unsupported capability
            _ => {
                trace!("XTGETTCAP: unknown capability: {}", cap);
                None
            }
        }
    }
}

// ========== Hex encode/decode (for XTGETTCAP) ==========

fn hex_encode(input: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(input.len() * 2);
    for &byte in input {
        output.push(b"0123456789ABCDEF"[(byte >> 4) as usize]);
        output.push(b"0123456789ABCDEF"[(byte & 0x0F) as usize]);
    }
    output
}

fn hex_decode(input: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(input.len() / 2);
    let mut iter = input.iter();
    while let (Some(&hi), Some(&lo)) = (iter.next(), iter.next()) {
        let hi = match hi {
            b'0'..=b'9' => hi - b'0',
            b'A'..=b'F' => hi - b'A' + 10,
            b'a'..=b'f' => hi - b'a' + 10,
            _ => continue,
        };
        let lo = match lo {
            b'0'..=b'9' => lo - b'0',
            b'A'..=b'F' => lo - b'A' + 10,
            b'a'..=b'f' => lo - b'a' + 10,
            _ => continue,
        };
        output.push((hi << 4) | lo);
    }
    output
}

/// The OSC parameters from `from` on, joined again with `;`: titles, URIs
/// and payloads may themselves contain `;`.
fn osc_rest<'a>(params: &[&'a [u8]], from: usize) -> std::borrow::Cow<'a, [u8]> {
    match params.get(from..).unwrap_or_default() {
        [] => std::borrow::Cow::Borrowed(&[]),
        [text] => std::borrow::Cow::Borrowed(text),
        fields => std::borrow::Cow::Owned(fields.join(&b';')),
    }
}

/// An 8-bit color as an X11 16-bit `rgb:` spec, as xterm replies
fn x11_rgb(r: u8, g: u8, b: u8) -> String {
    format!("rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}")
}

/// Decode `%XX` escapes in a URI component
fn percent_decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let hex = input
            .get(i + 1..i + 3)
            .filter(|h| h.iter().all(u8::is_ascii_hexdigit))
            .and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match (input[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    out
}

fn base64_decode(input: &[u8]) -> Option<Vec<u8>> {
    if let Ok(decoded) = base64_simd::STANDARD.decode_to_vec(input) {
        return Some(decoded);
    }
    // Preserve the existing treatment of whitespace and missing or
    // noncanonical padding in OSC 52 and OSC 99 payloads.
    let mut output = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;

    for &byte in input {
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        };
        buf = (buf << 6) | val as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(output)
}
