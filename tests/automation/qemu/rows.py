"""Measure text editing and scrolling on the login seat of a disposable guest."""
import argparse
import json
from pathlib import Path
import re
import statistics
import subprocess
import tempfile
import time

from PIL import ImageChops
from run import CACHE, HERE, ROOT, machine, wait_for

CASES = ("edit", "status", "scroll-one", "scroll-four", "preview", "overlap", "two-previews", "preview-band",
         "removed", "dense-bg", "prompt", "styled-prompt")
WORKER = r'''#!/usr/bin/python3
import base64
import os
from pathlib import Path
import time
import tty

tty.setraw(0)
def out(text):
    print(text, end="", flush=True)

scene = "\033[2J\033[H" + "\r\n".join(str(i) + " Dense terminal 日本語 " * 4 for i in range(34))
first, stop, count, mixed = map(int, Path("rows-plan").read_text().split())
out("\033[2 q" + (scene if first == 0 else ""))
for case in range(first, stop):
    if case == 4:
        out(scene)
        data = base64.b64encode((b"\xff\x00\x00" * 16 + b"\x00\xff\x00" * 16) * 24).decode()
        out("\033[3;20H\033_Ga=T,i=84,f=24,s=32,v=24,c=40,r=22,C=1,q=2;" + data + "\033\\")
    if case == 6:
        out("\033[3;68H\033_Ga=T,i=85,f=24,s=1,v=1,c=20,r=10,C=1,q=2;AAD/\033\\")
    if case == 8:
        out("\033_Ga=d,d=A,q=2;\033\\")
    if case == 9:
        cols, rows = os.get_terminal_size()
        stripes = ["".join(f"\033[{41 if (x + y) % 2 else 44}m " for x in range(cols))
                   for y in range(2)]
        patterns = ["".join(f"\033[{y+1};1H" + stripes[(y + i) % 2] for y in range(rows))
                    for i in range(2)]
    if case >= 10:
        out("\033[2J\033[Hheader 日本語\033[3;1H$ ")
    else:
        out("\033[999;1H")
    Path(f"ready-{case}").touch()
    for i in range(count):
        if os.read(0, 1) != b"x":
            raise RuntimeError("unexpected input")
        if case == 0:
            out(f"\033[17;3H{i:04} test 日本語")
        elif case == 1 and mixed:
            out(f"\033[17;3H{i:04} \033[1m編集 警告 認識 構築 日本語\033[0m "
                "\033[3mfoo->bar\033[0m\033[17;12H")
        elif case == 1:
            out(f"\033[?2026h\033[3;1H{i:04} test 日本語\033[33;1Hstatus {i:04}\033[?2026l")
        elif case == 7:
            out(f"\033[?2026h\033[31;3H{i:04} first\033[32;3H{i:04} 日本語"
                f"\033[33;3H{i:04} last\033[?2026l")
        elif case == 9:
            out("\033[?2026h\033[2J" + patterns[i % 2] + "\033[0m\033[H\033[?2026l")
        elif case == 10:
            out(f"\033[3;3H{i:04} test")
        elif case == 11:
            out(f"\033[3;3H\033[K\033[35m{i:04} 日本語 e\u0301\033[0m" + (" tail" if i % 2 == 0 else ""))
        elif case >= 4:
            out(f"\033[{12 if case == 5 else 33};3H{i:04} test 日本語")
        else:
            out((f"{i:03d} " + "journal text " * 6 + "\r\n") * (1 if case == 2 else 4))
    Path(f"done-{case}").touch()
    while not Path(f"next-{case}").exists():
        time.sleep(.01)
time.sleep(30)
'''


def resources(guest):
    stat, rss = guest.shell('pid=$(cat bcon.pid); cat /proc/$pid/stat; grep ^Rss: /proc/$pid/smaps_rollup').splitlines()
    return sum(map(int, stat.split()[13:15])), int(rss.split()[1])


def run(binary, reference, *, large=False, virgl=False, mixed=False):
    directory = Path(tempfile.mkdtemp(prefix="rows-", dir=CACHE))
    print(binary, directory, flush=True)
    size = (3840, 2160) if large else (1024, 768)
    cases = ("edit", "mixed", "scroll-one") if mixed else CASES
    count = 60 if mixed else (40 if large else 80)
    first = CASES.index("prompt") if large else 0
    with machine(directory, display=size, virgl=virgl) as guest:
        ticks = int(guest.shell("getconf CLK_TCK"))
        guest.shell(f"echo {first} {len(cases)} {count} {int(mixed)} >rows-plan")
        guest.shell("cat >bcon", binary.read_bytes())
        guest.shell("cat >worker.py", WORKER.encode())
        guest.shell("cat >mono.ttf && touch colors.png reverse.png", (CACHE / "mono.ttf").read_bytes())
        startup = (HERE / "start.sh").read_bytes().replace(
            b"export RUST_LOG=info,bcon::terminal::parser=trace", b"export RUST_LOG=info BCON_LATENCY=1")
        guest.shell("bash -s", startup)
        for index in range(first, len(cases)):
            name = cases[index]
            def wait_file(prefix):
                wait_for(name, lambda: guest.shell(f"test -f {prefix}-{index} && echo yes || true"), 15)

            wait_file("ready")
            time.sleep(.25)
            if index == first:
                print("KVM", guest.qmp("query-kvm")["enabled"],
                      guest.shell("grep 'Renderer: ' bcon.log | head -1").strip(), flush=True)
            offset = int(guest.shell("stat -c %s bcon.log"))
            start_cpu, _ = resources(guest)
            for _ in range(count):
                guest.qmp("send-key", keys=[{"type": "qcode", "data": "x"}], **{"hold-time": 10})
                time.sleep(.085 if large else .044)
            wait_file("done")
            time.sleep(.15)
            end_cpu, rss = resources(guest)
            picture = guest.frame(name)
            if picture.size != size:
                raise AssertionError(f"expected {size}, got {picture.size}")
            if name in ("preview", "overlap", "two-previews", "preview-band", "removed"):
                # The preview covers columns 19..58. Check both halves
                # and the underlying text after deleting the placement.
                colors = [picture.getpixel((x, 180)) for x in (280, 530)]
                expected = [(255, 0, 0), (0, 255, 0)]
                blue = picture.getpixel((770, 130)) == (0, 0, 255)
                if blue != (name in ("two-previews", "preview-band")):
                    raise AssertionError(f"unexpected second preview state in {name}")
                if name == "removed":
                    if any(rgb in expected for rgb in colors):
                        raise AssertionError("preview remained after deletion")
                elif colors != expected:
                    raise AssertionError(f"missing preview in {name}: {colors}")
            if name == "dense-bg":
                a, b, c = (picture.getpixel((x, 16)) for x in (32, 42, 52))
                if a != c or a == b:
                    raise AssertionError(f"missing alternating backgrounds: {a}, {b}, {c}")
            if ImageChops.difference(reference.setdefault(name, picture), picture).getbbox():
                raise AssertionError(f"{name} differs from the first binary")
            log = guest.shell(f"tail -c +{offset + 1} bcon.log")
            samples = [list(map(float, match)) for match in re.findall(
                r"latency: total ([\d.]+).*render ([\d.]+) \+ swap ([\d.]+)", log)]
            (directory / f"{name}.json").write_text(json.dumps(samples))
            if len(samples) < count * 7 // 8:
                raise AssertionError(f"{name} recorded only {len(samples)} key timings")
            summary = {stage: (statistics.median(values), sorted(values)[int(.95 * len(values))])
                       for stage, values in zip(("total", "render", "swap"), zip(*samples))}
            if index == first:
                # A startup stall can disappear from p95 or shift to a later
                # key when the input method loads its engine on a timer.
                sends = [float(v) for v in re.findall(r"latency: total .*? \+ send ([\d.]+)", log)]
                if sends:
                    print("First total, first send, slowest send (ms)", samples[0][0], sends[0], max(sends), flush=True)
            if name in ("preview", "mixed"):
                print(f"First {name} edit (total, render, swap) ms", samples[0], flush=True)
            print(name, len(samples), "p50/p95 ms", summary,
                  "CPU ms", 1000 * (end_cpu - start_cpu) / ticks, "RSS KiB", rss, flush=True)
            guest.shell(f"touch next-{index}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--mixed-styles", action="store_true", help="measure first and repeated Japanese bold edits")
    mode.add_argument("--prompts-4k", action="store_true", help="only run the two prompt cases at 3840x2160")
    parser.add_argument("--virgl", action="store_true", help="use the virgl guest adapter")
    parser.add_argument("binaries", nargs="*", type=Path)
    args = parser.parse_args()
    binaries = args.binaries
    if not binaries:
        subprocess.run(["cargo", "build", "--release", "--locked"], cwd=ROOT, check=True)
        binaries = [ROOT / "target/release/bcon"]
    reference = {}
    for binary in binaries:
        run(binary, reference, large=args.prompts_4k, virgl=args.virgl, mixed=args.mixed_styles)
