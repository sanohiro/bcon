"""Compare bcon visible cells with a local Alacritty reference checkout."""
import argparse
from collections import Counter
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
# Run these in a fresh 10x5 terminal with --cursor to compare actual CPRs.
CURSOR = {
    'el0': '1234567890\033[0Kb',
    'el1': '1234567890\033[1Kb',
    'el2': '1234567890\033[2Kb',
    'wrap-alt': '1234567890\033[?1049hx\033[?1049la',
    'wrap-save': '1234567890\0337\033[H\0338x',
    'alt-entry': '\033[2;4H\033[?1049h',
    'decaln': '\033[2;4H\033#8',
    'deccolm': '\033[2;4H\033[?3h',
    'alt-save': '\033[?1049h\033[3;4H\0337\033[?1049l\033[?1049h\0338',
    'ed1': '\033[2;3H\033[1J',
}
RESET = '\033[?1049l\033[0m\033[H\033[2J'


QUERIES = {'none': b'', 'size': b'\033[18t', 'color': b'\033]10;?\007', 'cursor': b'\033[6n'}


def wake_report(name, path):
    import select
    import termios
    import time
    import tty

    saved = termios.tcgetattr(0)
    try:
        with path.open('wb') as output:
            tty.setraw(0)
            time.sleep(.5)
            for _ in range(20):
                query = QUERIES[name]
                os.write(1, query)
                if query and select.select([0], [], [], .2)[0]:
                    output.write(os.read(0, 128) + b'\n')
                time.sleep(.08)
            time.sleep(.25)
    finally:
        termios.tcsetattr(0, termios.TCSANOW, saved)


def cursor_report(path):
    import select
    import termios
    import tty

    if os.get_terminal_size() != (10, 5):
        raise SystemExit('Use a dedicated 10x5 terminal')
    saved = termios.tcgetattr(0)
    try:
        with path.open('w') as output:
            tty.setraw(0)
            for name, seq in CURSOR.items():
                os.write(1, (RESET + seq + '\033[6n').encode())
                reply = b''
                while not reply.endswith(b'R') and select.select([0], [], [], 1)[0]:
                    reply += os.read(0, 64)
                print(name, repr(reply), file=output, flush=True)
    finally:
        os.write(1, RESET.encode())
        termios.tcsetattr(0, termios.TCSANOW, saved)


# Inject only into a throwaway copy. Use the same parser and buffering as
# bcon, without adding a fixture decoder or another crate to the product.
PROBE = r'''
#[test]
fn alacritty_reference_probe() {
    use std::fmt::Write;
    let root = std::path::PathBuf::from(std::env::var_os("BCON_RECORDINGS").unwrap());
    for line in std::fs::read_to_string(root.join("plan")).unwrap().lines() {
        let mut fields = line.split_whitespace();
        let name = fields.next().unwrap();
        let mut args = fields.map(|v| v.parse::<usize>().unwrap());
        let (cols, rows, history) = (args.next().unwrap(), args.next().unwrap(), args.next().unwrap());
        let bytes = std::fs::read(root.join(name)).unwrap();
        for chunk in [8192, 1] {
            let mut t = Terminal::with_scrollback(cols, rows, history, "xterm-256color").unwrap();
            for part in bytes.chunks(chunk.min(t.read_buf.len())) {
                t.read_buf[..part.len()].copy_from_slice(part);
                t.pending_output = 0..part.len();
                while t.has_buffered_output() {
                    t.process_pty_output(part.len()).unwrap();
                }
            }
            if name.starts_with("probe-") {
                std::fs::write(root.join(format!("{name}.cursor")),
                    format!("{};{}", t.grid.cursor_row + 1, (t.grid.cursor_col + 1).min(cols))).unwrap();
                break;
            }
            let mut output = String::new();
            let style = grid::CellAttrs::BOLD | grid::CellAttrs::DIM | grid::CellAttrs::ITALIC
                | grid::CellAttrs::INVERSE | grid::CellAttrs::HIDDEN | grid::CellAttrs::STRIKE;
            for y in 0..rows {
                for x in 0..cols {
                    let c = t.grid.cell(y, x);
                    let mut text = String::new();
                    for ch in c.grapheme.chars() { write!(text, "{:x},", ch as u32).unwrap(); }
                    writeln!(output, "{}\t{}\t{:?}\t{:?}\t{}\t{:?}\t{:?}\t{}\t{}",
                        text, c.width, c.fg, c.bg, (c.attrs & style).bits(), c.underline_style,
                        c.underline_color, c.hyperlink.as_ref().map_or("", |l| l.url.as_str()),
                        u8::from(x + 1 == cols && t.grid.is_line_wrapped(y))).unwrap();
                }
            }
            std::fs::write(root.join(format!("{name}.{chunk}")), output).unwrap();
        }
    }
}
'''
FIELDS = 'text width fg bg style underline underline_color link wrap'.split()
ANSI = 'Black Red Green Yellow Blue Magenta Cyan White'.split()


def color(value):
    if 'Named' in value:
        name = value['Named']
        if name in ('Foreground', 'Background'):
            return 'Default'
        return f"Indexed({ANSI.index(name.removeprefix('Bright')) + 8 * name.startswith('Bright')})"
    if 'Indexed' in value:
        return f"Indexed({value['Indexed']})"
    return 'Rgb({r}, {g}, {b})'.format(**value['Spec'])


def expected(cell):
    extra = cell['extra'] or {}
    flags = set(cell['flags'].split(' | '))
    text = cell['c'].replace('\t', ' ') + ''.join(extra.get('zerowidth', []))
    width = 0 if 'WIDE_CHAR_SPACER' in flags else 2 if 'WIDE_CHAR' in flags else 1
    masks = dict(BOLD=1, DIM=2, ITALIC=4, INVERSE=32, HIDDEN=64, STRIKEOUT=128)
    bits = sum(mask for flag, mask in masks.items() if flag in flags)
    styles = dict(UNDERLINE='Single', DOUBLE_UNDERLINE='Double', UNDERCURL='Curly',
                  DOTTED_UNDERLINE='Dotted', DASHED_UNDERLINE='Dashed')
    underline = next((v for k, v in styles.items() if k in flags), 'None')
    u = extra.get('underline_color')
    link = extra.get('hyperlink')
    return [text if width else '', str(width), color(cell['fg']), color(cell['bg']), str(bits),
            underline, f'Some({color(u)})' if u else 'None', link['inner']['uri'] if link else '',
            str(int('WRAPLINE' in flags))]


def compare(case, root):
    grid = json.loads((case / 'grid.json').read_text())
    raw = grid['raw']
    assert raw['zero'] == 0 and grid['display_offset'] == 0
    lines = (root / (case.name + '.8192')).read_bytes()
    same = lines == (root / (case.name + '.1')).read_bytes()
    cells = lines.decode().splitlines()
    assert len(cells) == grid['lines'] * grid['columns']
    counts, first = Counter(), {}
    for index, line in enumerate(cells):
        y, x = divmod(index, grid['columns'])
        base = expected(raw['inner'][grid['lines'] - 1 - y]['inner'][x])
        actual = line.split('\t')
        actual[0] = ''.join(chr(int(n, 16)) for n in actual[0].split(',') if n) if actual[1] != '0' else ''
        for key, a, b in zip(FIELDS, base, actual, strict=True):
            if a != b:
                counts[key] += 1
                first.setdefault(key, (y+1, x+1, a, b))
    print(case.name, dict(counts), first, '' if same else 'CHUNK DIFFERENCE')
    return counts, len(cells), same


def run(checkout, root):
    cases = sorted(p.parent for p in (checkout / 'alacritty_terminal/tests/ref').glob('*/grid.json'))
    if not cases:
        raise SystemExit('No Alacritty reference cases found')
    with (root / 'plan').open('w') as plan:
        for name, seq in CURSOR.items():
            print('probe-' + name, 10, 5, 0, file=plan)
            (root / ('probe-' + name)).write_bytes((RESET + seq).encode())
        for case in cases:
            size = json.loads((case / 'size.json').read_text())
            history = json.loads((case / 'config.json').read_text())['history_size']
            print(case.name, size['columns'], size['screen_lines'], history, file=plan)
            shutil.copyfile(case / 'alacritty.recording', root / case.name)
    shutil.copytree(ROOT / 'src', root / 'src')
    for f in ['Cargo.toml', 'Cargo.lock']:
        shutil.copyfile(ROOT / f, root / f)
    with (root / 'src/terminal/mod.rs').open('a') as f:
        f.write(PROBE)
    subprocess.run(['cargo', 'test', '--locked', '--bin', 'bcon', 'alacritty_reference_probe'],
                   cwd=root, check=True, env={**os.environ, 'BCON_RECORDINGS': str(root), 'SHELL': '/bin/sh'})
    for name in CURSOR:
        print(name, (root / ('probe-' + name + '.cursor')).read_text())
    results = [compare(c, root) for c in cases]
    print('cases', len(results), 'cells', sum(n for _, n, _ in results),
          'all fields match', sum(not d for d, _, _ in results),
          'text matches', sum(not d['text'] for d, _, _ in results),
          'chunk invariant', sum(s for _, _, s in results))
    if not all(s for _, _, s in results):
        raise SystemExit('Check the chunk-dependent output')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument('--checkout', type=Path)
    group.add_argument('--cursor', type=Path, help='write cursor replies from a dedicated 10x5 terminal')
    group.add_argument('--wake', choices=QUERIES, help='send spaced queries under --print-events')
    parser.add_argument('--replies', type=Path, help='output file for --wake')
    args = parser.parse_args()
    if bool(args.wake) != bool(args.replies):
        parser.error('--wake and --replies are used together')
    if args.cursor:
        cursor_report(args.cursor)
    elif args.wake:
        wake_report(args.wake, args.replies)
    else:
        with tempfile.TemporaryDirectory() as directory:
            run(args.checkout, Path(directory))
