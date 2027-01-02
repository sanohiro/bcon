//! Random programs, resizes and user actions against the whole terminal.
//!
//! Two terminals receive the same bytes, split differently. Both must end in
//! the same state, and no input may panic or leave inconsistent rows.
//! `BCON_RANDOM_SECS` and `BCON_RANDOM_SEED` run more cases than the suite.

use super::*;

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self { Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1) }

    fn n(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str { items[self.n(items.len())] }
}

const TEXT: &[&str] = &[
    "a", "hello world ", "漢字", "日本語の長い文章をここに書いて折り返す。", "😀", "❤\u{fe0f}", "e\u{301}", "👩\u{200d}💻", "🇯🇵", "\u{200d}", "\u{301}",
    "──│┼", "각", "क्षि", "0123456789012345678901234567890123456789", "          ", "\u{3000}", "https://example.com/a?b=c ", "src/main.rs:12 ", "\u{e0b0}",
];
const CONTROLS: &[&str] = &[
    "\r\n", "\r\n", "\n", "\r", "\x08", "\t", "\x1bM", "\x1bD", "\x1b7", "\x1b8", "\x1b[m", "\x1b[7m", "\x1b[38;5;200m", "\x1b[48;2;1;2;3m", "\x1b[4:3m",
    "\x1b[4h", "\x1b[4l", "\x1b[?7l", "\x1b[?7h", "\x1b[?6h", "\x1b[?6l", "\x1b[?1049h", "\x1b[?1049l", "\x1b[r", "\x1b[2;4r", "\x1b[H", "\x1b[K", "\x1b[2K",
    "\x1b[J", "\x1b[2J", "\x1b[3J", "\x1b[3b", "\x1b[?1003h", "\x1b[?1006h", "\x1b[>5u", "\x1b[<u", "\x1b[?25l", "\x1b#8", "\x1b[!p", "\x1bc", "\x18", "\x1b", "\x1b[",
    "\x1b[1;1;2;5$z", "\x1b[1;1;2;5;1;2;3;1$v", "\x1b[999999999999C", "\x1b[65535;65535H", "\x1b[65535S", "\x1b[65535@", "\x1b[65535L",
];
const STRINGS: &[&str] = &[
    "\x1b]8;;http://a.b/c\x07", "\x1b]8;;\x1b\\", "\x1b]133;A\x07$ \x1b]133;B\x07", "\x1b]133;C\x07", "\x1b]133;D;1\x07", "\x1b]0;title\x07", "\x1b]2;", "\x1b]66;s=2:w=1;ab\x07",
    "\x1b]1337;SetMark\x07", "\x1b]4;1;#ff0000\x07", "\x1b]104\x07", "\x1b]52;c;YQ==\x07",
    "\x1bPq#1;2;50;20;90!9~#2ABC@-#1!3N\x1b\\", "\x1bP0;1q\"1;1;12;40#3~~@@??AA$-#4!12~-~-~\x1b\\", "\x1bPq!99999999~\x1b\\", "\x1bPq\"1;1;99999999;99999999~\x1b\\",
    "\x1b_Ga=T,i=1,f=24,s=2,v=1;AAAA////\x1b\\", "\x1b_Ga=T,i=2,f=24,s=1,v=2,c=5,r=3,z=-1;AAAA////\x1b\\", "\x1b_Ga=p,i=1,p=3,c=4,r=2,C=1\x1b\\", "\x1b_Ga=p,i=2,P=1,Q=3,H=-2,V=5\x1b\\",
    "\x1b_Ga=T,U=1,i=1,c=2,r=2,f=24,s=1,v=1;AAAA\x1b\\", "\x1b_Ga=d,d=i,i=1\x1b\\", "\x1b_Ga=d\x1b\\", "\x1b_Ga=t,i=3,f=24,s=1,v=2,m=1;AAAA\x1b\\", "\x1b_Gm=0;////\x1b\\",
    "\x1b_Ga=f,i=1,f=24,s=1,v=1,z=40;AAAA\x1b\\", "\x1b_Ga=T,f=24,s=4294967295,v=4294967295;AAAA\x1b\\", "\x1b_Ga=p,i=1,c=4294967295,r=4294967295\x1b\\", "\x1bP$qm\x1b\\", "\x1bP+q544e\x1b\\",
];

fn program(r: &mut Rng, cols: usize, rows: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..1 + r.n(30) {
        match r.n(10) {
            0..=3 => out.extend_from_slice(r.pick(TEXT).as_bytes()),
            4..=5 => out.extend_from_slice(r.pick(CONTROLS).as_bytes()),
            6 => out.extend_from_slice(r.pick(STRINGS).as_bytes()),
            7 => {
                let end = b"ABCDGdXP@LMSTbEFIZ"[r.n(18)] as char;
                out.extend_from_slice(format!("\x1b[{}{end}", r.n(cols + 3)).as_bytes());
            }
            _ => out.extend_from_slice(format!("\x1b[{};{}H", r.n(rows + 2), r.n(cols + 2)).as_bytes()),
        }
    }
    // Damage some of it, as a broken connection or a binary file would.
    for _ in 0..[0, 0, 1, 5][r.n(4)] {
        let at = r.n(out.len());
        match r.n(3) {
            0 => out[at] = r.n(256) as u8,
            1 => out.insert(at, r.n(256) as u8),
            _ => out.truncate(at + 1),
        }
    }
    out
}

fn feed(t: &mut Terminal, data: &[u8], r: &mut Rng, limit: usize) {
    let mut at = 0;
    while at < data.len() {
        let end = (at + 1 + r.n(limit)).min(data.len());
        t.read_buf[..end - at].copy_from_slice(&data[at..end]);
        t.pending_output = 0..end - at;
        while t.has_buffered_output() { t.process_pty_output(end - at).unwrap(); }
        at = end;
    }
}

/// Actions of the user, which never change what the program wrote.
fn act(t: &mut Terminal, r: &mut Rng) {
    let (cols, rows) = (t.grid.cols(), t.grid.rows());
    let (row, col) = (r.n(rows), r.n(cols));
    match r.n(16) {
        0 => { t.scroll_back(1 + r.n(9)); }
        1 => { t.scroll_forward(1 + r.n(9)); }
        2 => t.scroll_to_bottom(),
        3 => t.start_selection(row, col, r.n(2) == 0),
        4 => t.select_word(row, col, "", r.n(2) == 0),
        5 => t.select_line(row),
        6 => t.clear_selection(),
        7 => t.enter_copy_mode(),
        8 if t.copy_mode.is_some() => match r.n(8) {
            0 => t.copy_mode_toggle_selection(r.n(2) == 0),
            1 => t.copy_mode_word(r.n(2) == 0),
            2 => t.copy_mode_goto_top(),
            3 => t.copy_mode_page_up(),
            4 => t.copy_mode_goto_line_end(),
            5 => t.copy_mode_matching_bracket(),
            6 => t.copy_mode_toggle_lines(),
            _ => t.copy_mode_move(r.n(9) as isize - 4, r.n(9) as isize - 4),
        },
        9 => t.exit_copy_mode(),
        10 => { let _ = t.visible_targets(); }
        11 => { t.click_prompt(row, col); }
        12 => t.grid.clear_dirty(),
        13 => {
            t.start_search();
            t.append_search_text(r.pick(&["a", "日本", "0123", " ", "e\u{301}", "//"]));
            t.execute_search();
        }
        14 => t.search = None,
        _ => { for row in 0..rows { let _ = t.display_cell(row, col); } }
    }
    let _ = t.get_selection_text();
}

fn check(t: &Terminal) -> Result<(), String> {
    let g = &t.grid;
    let (cols, rows) = (g.cols(), g.rows());
    let ok = |cond: bool, what: &str| if cond { Ok(()) } else { Err(what.to_string()) };
    ok(g.cursor_row < rows && g.cursor_col <= cols, "cursor outside the screen")?;
    ok(t.scroll_offset <= g.scrollback_len(), "view outside the history")?;
    ok(g.erased_ends_are_blank(), "text in the erased end of a row")?;
    // The history is wrapped again only after leaving the alternate screen.
    let first = if g.is_alternate_screen() { g.scrollback_len() } else { 0 };
    for row in first..g.scrollback_len() + rows {
        let cells = g.row_cells(row);
        ok(cells.len() == cols, "row width")?;
        for (col, cell) in cells.iter().enumerate() {
            ok(cell.width != 2 || cells.get(col + 1).is_some_and(|tail| tail.width == 0), "wide character without its second half")?;
            ok(cell.width != 0 || col > 0 && cells[col - 1].width == 2, "second half without a wide character")?;
        }
    }
    for id in g.placed_image_ids() {
        ok(t.images.images.contains_key(&id), "placement of a missing image")?;
    }
    Ok(())
}

fn state(t: &Terminal) -> String {
    let g = &t.grid;
    let rows: Vec<_> = (0..g.scrollback_len() + g.rows()).map(|row| g.row_cells(row)).collect();
    let images: Vec<_> = g.image_placements.iter().map(|p| (p.row, p.col, p.width_cells, p.height_cells)).collect();
    format!("{:?}", (g.cursor_row, g.cursor_col, g.scroll_region(), images, rows))
}

fn run(seed: u64) -> Result<(), String> {
    let mut r = Rng::new(seed);
    let (cols, rows) = (2 + r.n(50), 1 + r.n(9));
    let mut terminals = [(); 2].map(|_| {
        let mut t = Terminal::test_with_scrollback(cols, rows, 15);
        t.resize_with_cells(cols, rows, 8, 16);
        t
    });
    // Splits and actions may differ. Programs and resizes are the same.
    let mut private = [Rng::new(seed ^ 0x5555), Rng::new(seed ^ 0xaaaa)];
    for step in 0..8 {
        let data = program(&mut r, terminals[0].grid.cols(), terminals[0].grid.rows());
        let size = (r.n(3) == 0).then(|| (2 + r.n(60), 1 + r.n(10), [(8, 16), (8, 16), (5, 11)][r.n(3)], r.n(2) == 0));
        for (i, (t, own)) in terminals.iter_mut().zip(&mut private).enumerate() {
            let limit = [4096, [1, 3, 9, 40][own.n(4)]][i];
            feed(t, &data, own, limit);
            let fail = |e: String| format!("{e} at step {step}, {cols}x{rows}, after \"{}\", then {size:?}", data.escape_ascii());
            check(t).map_err(fail)?;
            act(t, own);
            if let Some((cols, rows, (w, h), edited)) = size {
                t.grid.line_editor = edited;
                t.resize_with_cells(cols, rows, w, h);
                check(t).map_err(fail)?;
            }
        }
        let [a, b] = terminals.each_ref().map(state);
        if a != b {
            let at = a.bytes().zip(b.bytes()).position(|(a, b)| a != b).unwrap_or(0);
            let part = |s: &str| String::from_utf8_lossy(&s.as_bytes()[at.saturating_sub(200)..(at + 80).min(s.len())]).into_owned();
            return Err(format!("different splits differ at step {step}, {cols}x{rows}, after \"{}\", then {size:?}\n {}\n {}", data.escape_ascii(), part(&a), part(&b)));
        }
    }
    Ok(())
}

#[test]
fn random_programs_resizes_and_actions_stay_consistent() {
    let var = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    let first = var("BCON_RANDOM_SEED").unwrap_or(1);
    let end = var("BCON_RANDOM_SECS").map(|s| std::time::Instant::now() + std::time::Duration::from_secs(s));
    let mut failures = Vec::new();
    for seed in first.. {
        if end.map_or(seed >= first + 300, |end| std::time::Instant::now() >= end) || failures.len() == 5 { break; }
        let result = std::panic::catch_unwind(|| run(seed))
            .unwrap_or_else(|p| Err(format!("panic: {:?}", p.downcast_ref::<String>().cloned().or(p.downcast_ref::<&str>().map(|s| s.to_string())))));
        if let Err(e) = result { failures.push(format!("seed {seed}: {e}")); }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Found by the test above: these ended differently when split.
#[test]
fn damaged_sequences_do_not_depend_on_splits() {
    for data in [&b"\x1b\x84Pq!9~\x1b\xf7ab"[..], b"a\xec\x1b\x1b"] {
        let [whole, split] = [data.len(), 1].map(|size| {
            let mut t = Terminal::test_with_scrollback(20, 4, 15);
            t.resize_with_cells(20, 4, 8, 16);
            for part in data.chunks(size) { feed(&mut t, part, &mut Rng::new(1), part.len().max(4096)); }
            state(&t)
        });
        assert!(whole == split, "{}", data.escape_ascii());
    }
}
