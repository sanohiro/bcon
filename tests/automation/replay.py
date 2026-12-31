#!/usr/bin/env python3
"""Compare how fast two revisions process recorded program output.

  replay.py record                      record common programs into work/replay/rec
  replay.py compare OLD NEW [BENCH...]  build both with the release profile and time them

Runs alternate as OLD NEW NEW OLD on one CPU. BENCH names ignored tests of the
tree to run as well, such as bench_history_rows or bench_sixel_decode.
Recordings contain local file names. Keep them out of the repository.
"""
import argparse, collections, fcntl, hashlib, os, pathlib, platform, pty, re, select
import shutil, signal, statistics, struct, subprocess, sys, tempfile, termios, time

ROOT = pathlib.Path(__file__).resolve().parents[2]
WORK = ROOT / "work/replay"
UNITS = {"ns": 1e-3, "µs": 1, "ms": 1e3, "s": 1e6}

# Appended to each revision, so that both run the same measurement.
TESTS = {
    "src/terminal/mod.rs": r'''
#[cfg(test)]
#[test]
#[ignore = "timing"]
fn replay_recordings() {
    let mut files: Vec<_> = std::fs::read_dir(std::env::var("BCON_RECORDINGS").unwrap()).unwrap().map(|f| f.unwrap().path()).collect();
    files.sort();
    for path in files {
        let data = std::fs::read(&path).unwrap();
        let mut t = Terminal::test_with_scrollback(160, 48, 10000);
        let repeat = (4_000_000 / data.len()).max(1);
        let mut best = f64::MAX;
        for _ in 0..3 {
            let start = std::time::Instant::now();
            for chunk in (0..repeat).flat_map(|_| data.chunks(4096)) {
                t.read_buf[..chunk.len()].copy_from_slice(chunk);
                t.pending_output = 0..chunk.len();
                while t.has_buffered_output() { t.process_pty_output(chunk.len()).unwrap(); }
                // Like the renderer, expand damaged rows except plain ones.
                for row in 0..48 {
                    if !t.grid.is_row_dirty(row) { continue; }
                    let line = t.grid.display_row(row, 0).unwrap();
                    if line.ascii().is_none() { std::hint::black_box(line.cells()); }
                }
                t.grid.clear_dirty();
            }
            best = best.min(start.elapsed().as_secs_f64());
        }
        println!("replay {} {:.1} MB/s", path.file_name().unwrap().to_str().unwrap(), (data.len() * repeat) as f64 / best / 1e6);
    }
}
''',
    "src/font/emoji.rs": r'''
#[cfg(test)]
#[test]
#[ignore = "timing"]
fn replay_new_emoji() {
    let path = "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf";
    if !std::path::Path::new(path).exists() { return; }
    for height in [20, 32] {
        let mut atlas = EmojiAtlas::new(Some((path, 0)));
        atlas.ensure_grapheme("😀", height);
        let start = std::time::Instant::now();
        let n = (0x1f601..0x1f650u32).filter_map(char::from_u32).filter(|ch| atlas.ensure_grapheme(&ch.to_string(), height).is_some()).count();
        println!("new emoji, row {height} {:.1}µs", start.elapsed().as_secs_f64() * 1e6 / n.max(1) as f64);
    }
}
''',
}


def capture(name, argv, keys, wait):
    if not shutil.which(argv[0]):
        print("skipped, not installed:", argv[0])
        return
    with tempfile.TemporaryDirectory(dir=WORK) as home:
        pid, fd = pty.fork()
        if pid == 0:
            os.chdir(ROOT)
            os.execvpe(argv[0], argv, dict(PATH=os.environ["PATH"], HOME=home, TERM="xterm-256color",
                                           COLORTERM="truecolor", LANG="C.UTF-8", SHELL="/bin/bash"))
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 48, 160, 1280, 768))
        data = b""

        def drain(seconds):
            nonlocal data
            end = time.monotonic() + seconds
            while (left := end - time.monotonic()) > 0:
                if select.select([fd], [], [], left)[0]:
                    try:
                        data += os.read(fd, 65536)
                    except OSError:
                        return

        drain(1)
        for key in keys:
            try:
                os.write(fd, key)
            except OSError:
                break
            drain(wait)
        for sig in signal.SIGHUP, signal.SIGKILL:
            try:
                os.kill(pid, sig)
            except ProcessLookupError:
                pass
            drain(0.2)
        os.close(fd)
        os.waitpid(pid, 0)
    (WORK / "rec" / name).write_bytes(data)
    print(f"{name:8} {len(data)} bytes")


def record():
    (WORK / "rec").mkdir(parents=True, exist_ok=True)
    page, find = [b"\x04"] * 8 + [b"j"] * 20, [b"/fn \r", b"n", b"n", b":vsplit\r", b"\x06"]
    source = "src/main.rs"
    capture("nvim", ["nvim", "--clean", "-c", "syntax on | set number cursorline", source],
            page + find + ["ihello 日本\x1b".encode(), b"v5j", b"\x1b"], .12)
    capture("vim", ["vim", "-u", "NONE", "-c", "set nocp nu hls | syntax on", source], page + find, .12)
    capture("emacs", ["emacs", "-nw", "-Q", source], [b"\x16"] * 6 + [b"\x0e"] * 15 + [b"\x183"], .2)
    tmux = ["tmux", "-L", f"bcon-replay-{os.getpid()}"]
    capture("tmux", tmux + ["-f", "/dev/null"], [
        b"ls --color -la src\r", b"\x02%", b"git log --stat --color | head -300\r", b'\x02"',
        b"top -d 0.3\r", b"", b"\x02o", b"head -2000 src/main.rs\r", b"", b"\x02d"], .6)
    if shutil.which("tmux"):
        subprocess.run(tmux + ["kill-server"], stderr=subprocess.DEVNULL)
    capture("htop", ["htop", "-d", "3"], [b"", b"", b"\x1b[B", b"\x1b[B", b"\x1b[6~", b"", b"q"], .4)
    capture("top", ["top", "-d", "0.3"], [b"", b"", b"1", b"", b"q"], .4)
    capture("less", ["less", "-R", "src/terminal/grid.rs"], [b" "] * 12 + [b"j"] * 20 + [b"/fn\r", b"n", b"G", b"q"], .08)
    capture("fzf", ["bash", "-c", "find src tests -type f | fzf --preview 'head -60 {}'"],
            [b"m", b"a", b"i", b"\x1b[A", b"\x1b[A", b"\x7f", b"\x1b"], .4)
    capture("gitlog", ["bash", "-c", "git --no-pager log -p --stat --color -n 12; ls --color=always -laR /etc 2>/dev/null | head -2000"], [], 2)
    capture("man", ["man", "bash"], [b" "] * 10 + [b"q"], .1)


def build(rev):
    sha = subprocess.check_output(["git", "rev-parse", "--short=10", rev + "^{commit}"], cwd=ROOT, text=True).strip()
    name = f"{sha}-{hashlib.sha256(repr(TESTS).encode()).hexdigest()[:8]}"
    binary, tree = WORK / "bin" / name, WORK / "tree" / name
    if not binary.exists():
        print(f"building {rev} ({sha})", file=sys.stderr)
        shutil.rmtree(tree, ignore_errors=True)
        tree.mkdir(parents=True)
        binary.parent.mkdir(exist_ok=True)
        archive = subprocess.Popen(["git", "archive", sha], cwd=ROOT, stdout=subprocess.PIPE)
        subprocess.run(["tar", "xmf", "-", "-C", tree], stdin=archive.stdout, check=True)
        if archive.wait():
            sys.exit("git archive failed")
        for path, test in TESTS.items():
            with open(tree / path, "a") as out:
                out.write(test)
        log = subprocess.run(["cargo", "test", "--locked", "--release", "--bin", "bcon", "--no-run"], cwd=tree, text=True,
                             stderr=subprocess.PIPE, env={**os.environ, "CARGO_TARGET_DIR": str(WORK / "target")})
        built = re.search(r"Executable .*\((.*)\)", log.stderr)
        if log.returncode or not built:
            sys.exit(log.stderr[-6000:])
        shutil.copy(tree / built[1], binary)
    return binary, tree


def compare(args):
    if not any((WORK / "rec").glob("*")):
        sys.exit("no recordings, run: replay.py record")
    builds = [build(args.old), build(args.new)]
    model = re.search(r"model name\s*: (.*)", pathlib.Path("/proc/cpuinfo").read_text())
    print(f"{model[1] if model else platform.machine()}, CPU {args.cpu}, load {os.getloadavg()[0]:.1f}, "
          f"{args.old} -> {args.new}, {2 * args.rounds} runs each")
    samples = collections.defaultdict(lambda: ([], []))
    env = {**os.environ, "BCON_RECORDINGS": str(WORK / "rec")}
    for side in [0, 1, 1, 0] * args.rounds:
        binary, tree = builds[side]
        run = subprocess.run(["taskset", "-c", str(args.cpu), binary, "replay_", *args.bench, "--ignored", "--nocapture",
                              "--test-threads=1"], cwd=tree, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if run.returncode:
            sys.exit(run.stdout[-6000:])
        with open(WORK / "last.log", "a" if samples else "w") as log:
            log.write(f"## {'NEW' if side else 'OLD'}\n{run.stdout}")
        for line in run.stdout.splitlines():
            # Memory per row differs between revisions. It stays in the log.
            line = re.sub(r"^test \S+ \.\.\. |\d+ B/row", "", line.strip())
            if "finished in" in line:
                continue
            pattern = r"([\d.]+) ?(MB/s|ns|µs|ms|s)\b"
            case = " ".join(re.sub(pattern, "#", line).split())
            for i, (value, unit) in enumerate(re.findall(pattern, line)):
                rate = unit == "MB/s"
                samples[f"{case} [{i}]", rate][side].append(float(value) * (1 if rate else UNITS[unit]))
    print(f"{'case':58}{'best old':>10}{'best new':>10}{'speedup':>9}{'median':>9}")
    for (case, rate), (old, new) in samples.items():
        if not old or not new:
            continue
        best = max if rate else min
        pairs = (best(old), best(new)), (statistics.median(old), statistics.median(new))
        gains = [(b / a if rate else a / b) if a and b else 0 for a, b in pairs]
        print(f"{case[:50]:51}{'MB/s' if rate else 'us':7}{pairs[0][0]:10.1f}{pairs[0][1]:10.1f}{gains[0]:9.3f}{gains[1]:9.3f}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(required=True)
    commands.add_parser("record").set_defaults(run=lambda _: record())
    sub = commands.add_parser("compare")
    sub.add_argument("old")
    sub.add_argument("new")
    sub.add_argument("bench", nargs="*")
    sub.add_argument("--rounds", type=int, default=3, help="repetitions of OLD NEW NEW OLD (default 3)")
    sub.add_argument("--cpu", type=int, default=1)
    sub.set_defaults(run=compare)
    args = parser.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
