"""Measure search and history materialization in a disposable copy of bcon."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]

# Count reserved Cell vector storage only. This excludes the compact rows,
# text returned to the caller, and any nested heap allocations.
GRID = r"""
#[cfg(test)]
impl Grid {
    pub(super) fn dense_history(&self) -> (usize, usize) {
        let cells = || self.scrollback.iter().filter_map(|row| row.cells.get());
        (cells().count(), cells().map(|v| v.capacity() * std::mem::size_of::<Cell>()).sum())
    }
}
"""
PROBE = r"""
#[test]
fn ghost_history_cost() {
    for (kind, data) in [("ascii", "a".repeat(96)), ("style", format!("\x1b[31m{}\x1b[m", "a".repeat(96))),
                         ("cjk", "日本語".repeat(16)), ("emoji", "😀".repeat(48))] {
        let mut t = Terminal::new(100, 37).unwrap();
        let line = data + "\r\n";
        for _ in 0..10037 {
            t.read_buf[..line.len()].copy_from_slice(line.as_bytes());
            t.pending_output = 0..line.len();
            while t.has_buffered_output() { t.process_pty_output(line.len()).unwrap(); }
        }
        let history = t.grid.scrollback_len();
        let before = t.grid.dense_history();
        for (query, regex) in [("missing",false), ("aa",false), (".",true), ("日本",false)] {
            t.start_search();
            t.append_search_text(query);
            t.search.as_mut().unwrap().regex = regex;
            let mut times = vec![];
            for _ in 0..5 {
                let start = std::time::Instant::now();
                t.execute_search();
                times.push(start.elapsed());
            }
            times.sort();
            let hits = &t.search.as_ref().unwrap().matches;
            eprintln!("{kind} {query} {:?} {} {}", times[2], hits.len(), hits.allocated_bytes());
            let expected = hits.len();
            let mut slices = Vec::new();
            let start = std::time::Instant::now();
            t.submit_search();
            slices.push(start.elapsed());
            while t.search_pending() {
                let start = std::time::Instant::now();
                t.advance_search();
                slices.push(start.elapsed());
            }
            assert_eq!(t.search.as_ref().unwrap().matches.len(), expected);
            eprintln!("{kind} {query} slices {} longest {:?}", slices.len(), slices.iter().max().unwrap());
            t.end_search();
        }
        let searched = t.grid.dense_history();
        let start = std::time::Instant::now();
        let text = t.range_text(0, 0, 0, history - 1, 100);
        eprintln!("{kind} {history} copied {} {:?} {before:?} {searched:?} {:?}", text.len(),
            start.elapsed(), t.grid.dense_history());
        assert_eq!(t.grid.dense_history(), before);
    }
}
"""


def main():
    with tempfile.TemporaryDirectory() as directory:
        target = Path(directory)
        shutil.copytree(ROOT / "src", target / "src")
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copy2(ROOT / name, target / name)
        for name, source in (("grid.rs", GRID), ("mod.rs", PROBE)):
            with (target / "src/terminal" / name).open("a") as stream:
                stream.write(source)
        env = dict(os.environ, SHELL="/bin/sh")
        env.setdefault("CARGO_TARGET_DIR", str(ROOT / "target"))
        subprocess.run(
            ["cargo", "test", "--release", "--locked", "--manifest-path", target / "Cargo.toml",
             "--bin", "bcon", "ghost_history_cost", "--", "--nocapture"],
            check=True, env=env, cwd=ROOT,
        )


if __name__ == "__main__":
    main()
