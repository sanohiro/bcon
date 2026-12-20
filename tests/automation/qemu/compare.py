"""Run the same workloads in isolated virtual consoles and compare QMP frames."""

import argparse
import hashlib
import json
import os
import statistics
import subprocess
import tempfile
import time
import traceback
from concurrent.futures import ThreadPoolExecutor
from html import escape
from pathlib import Path

from gui import TABBY_GUI, TABBY_SHA, prepare_tabby
from gui import GUI, EXTRA_GUI, EXTRA_TERMS, RIO_GUI, prepare, prepare_extra, prepare_rio
from playback import capture, complete_playback, HD, RATES, SECONDS, SHARED, valid_audio
from PIL import Image, ImageChops
from run import CACHE, EDITORS, HERE, ROOT, has_color, machine, wait_for
from scenarios import DOCUMENT, OUTPUT, TUI
from screen import Font, bars, video

PASTES = {"clipboard": "bcon-52", "tmux": "tmux52", "nvim52": "nvim52"}
DEFAULT_TERMS = ("bcon", "kitty", "wezterm", "ghostty", *EXTRA_TERMS)
TERMS = (*DEFAULT_TERMS, "rio", "tabby")
BURSTS = ("burst", "cjkburst", "emojiburst", "regionburst")
CASES = (
    "probe",
    "idle",
    "latency",
    "typing",
    "click",
    "touchpad",
    "scroll",
    "flood",
    *BURSTS,
    "listing",
    "syncls",
    "buffered",
    "bdir",
    "mixed",
    "preview",
    "kittyload",
    *RATES,
    "input",
    "keys",
    *PASTES,
    "bash",
    "zsh",
    "style",
    "geometry",
    "unicode",
    "sixel",
    "kitty",
    *OUTPUT,
    *EDITORS,
    *TUI,
    "ime",
)


def kitty_command():
    return "$HOME/kitty-build/bin/kitty" if os.getenv("BCON_COMPARE_KITTY_TXZ") else "kitty"


def foot_command():
    return "$HOME/foot-build/foot" if os.getenv("BCON_COMPARE_FOOT_BUILD") else "foot"


def upload(g, term, result, warm):
    if term == "foot" and os.getenv("BCON_COMPARE_FOOT_BUILD"):
        # Use the matching terminfo entries without replacing the guest package.
        build = Path(os.environ["BCON_COMPARE_FOOT_BUILD"])
        archive = subprocess.check_output(["tar", "-C", build, "-cf", "-", "foot", "f/foot", "f/foot-direct"])
        result["foot_sha256"] = hashlib.sha256((build / "foot").read_bytes()).hexdigest()
        g.shell("mkdir foot-build && tar -xf - -C foot-build", archive)

    if term == "kitty" and os.getenv("BCON_COMPARE_KITTY_TXZ"):
        archive = Path(os.environ["BCON_COMPARE_KITTY_TXZ"]).read_bytes()
        result["kitty_sha256"] = hashlib.sha256(archive).hexdigest()
        g.shell("mkdir kitty-build && tar -xJf - -C kitty-build", archive)
        del archive
    if term == "bcon" and os.getenv("BCON_FRAME_TIMING") == "1":
        g.shell("touch frame-timing")
        result["frame_timing"] = True
    if term == "bcon" and os.getenv("BCON_LATENCY") == "1":
        g.shell("touch key-timing")
        result["key_timing"] = True
    if term == "bcon" and os.getenv("BCON_STARTUP_TIMING") == "1":
        g.shell("touch startup-timing")
    if term == "bcon" and os.getenv("BCON_VIDEO_TIMING") == "1":
        g.shell("touch video-timing")
        result["video_timing"] = True
    if warm:
        g.shell("touch warm")
    binary = ROOT / "target/release/bcon"
    subprocess.run(["strip", "-o", g.tmp / "bcon", binary], check=True)
    image = Image.new("RGB", (96, 48), "red")
    image.paste("blue", (48, 0, 96, 48))
    image.save(g.tmp / "colors.png")
    image.transpose(Image.Transpose.FLIP_LEFT_RIGHT).save(g.tmp / "reverse.png")
    video(g.tmp / "bars.y4m")
    (g.tmp / "comparison").write_text(term)
    archive = subprocess.check_output(
        [
            "tar",
            "cf",
            "-",
            "-C",
            HERE,
            "worker.py",
            "start.sh",
            "scenarios.py",
            "compare_worker.py",
            "touchpad.py",
            "playback.py",
            "desktop.sh",
            "-C",
            CACHE,
            "mono.ttf",
            "-C",
            g.tmp,
            "comparison",
            "colors.png",
            "reverse.png",
            "bars.y4m",
            "bcon",
        ]
    )
    g.shell(
        "tar --warning=no-timestamp -xf - && chmod +x compare_worker.py && bash start.sh", archive
    )
    if term != "bcon":
        # Weston only announces a pointer to new clients after actual motion.
        wait_for("Weston", lambda: g.shell("test -e need-pointer && echo yes || true"), 30)
        g.pointer(100, 140)
        g.pointer(1000, 747)
        g.shell("touch pointer-ready")
    g.shell("timeout 40 sh -c 'until test -p launch.fifo; do sleep .01; done'")
    start = time.perf_counter()
    g.shell("echo start >launch.fifo")
    while color_mask(g.frame(), (53, 184, 104)).histogram()[255] < 1000:
        if time.perf_counter() - start > 30:
            raise TimeoutError("first PTY marker")
        time.sleep(0.002)
    result["visible_ms"] = round(1000 * (time.perf_counter() - start), 2)
    result["warm"] = warm
    if term == "tabby":
        # Give the terminal focus after the first fit in Weston kiosk mode.
        time.sleep(.6)
        g.pointer(250, 160, "left")
        g.pointer(250, 160, "left", False)
        g.pointer(1000, 747)
    if term == "wezterm":
        wait_for(
            "initial window",
            lambda: color_mask(g.frame("window"), (53, 184, 104)).histogram()[255] > 1500,
            25,
        )
        g.keys("alt+ret")
    g.ready("boot")
    time.sleep(0.35)
    frame = g.frame("boot")
    result["display"] = frame.size
    x, y, x2, y2 = marker(frame)
    if x > 30 or y > 30:
        raise RuntimeError("terminal is not fullscreen")
    return x, y, (x2 - x) // 16, y2 - y


def marker(im):
    return color_mask(im, (53, 184, 104)).getbbox()


def color_mask(im, rgb):
    return (
        ImageChops.difference(im, Image.new("RGB", im.size, rgb))
        .convert("L")
        .point(lambda n: 255 if n < 3 else 0)
    )


def command(g, name):
    g.shell(f"echo {name} >pending && mv pending request")


def finish(g, name):
    g.shell(f"timeout 30 sh -c 'until test -f {name}.done; do sleep .1; done'")
    info = json.loads(g.shell(f"cat {name}.done"))
    g.ready(name + "-after")
    if "error" in info:
        raise RuntimeError(info["error"])
    return info


def scroll(g, layout):
    x, y, w, h = layout
    seen = {}
    polls = []
    start = time.perf_counter()
    g.qmp("send-key", keys=[{"type": "qcode", "data": "x"}], **{"hold-time": 30})
    while time.perf_counter() - start < 6:
        im = g.frame()
        polls.append(time.perf_counter())
        r, green, blue = im.getpixel((x + w * 3, y + h // 2))
        if (green, blue) == (96, 201) and 50 < r <= 170:
            seen.setdefault(r - 50, round(1000 * (time.perf_counter() - start), 2))
            if r == 170:
                break
    im.save(g.artifacts / "scroll.png")
    g.key("ret")
    return seen, [round(1000 * (b - a), 3) for a, b in zip(polls, polls[1:])]


def terminal_counters(g):
    # syscr counts process-wide read-like calls, including non-PTY fds.
    # The context switch fields in /proc/PID/status describe the main thread.
    data = g.shell("p=/proc/$(cat terminal.pid); cat $p/io; grep ctxt_switches $p/status")
    fields = dict(line.split(":", 1) for line in data.splitlines())
    return {k: int(fields[k]) for k in ("syscr", "voluntary_ctxt_switches", "nonvoluntary_ctxt_switches")}


def measure_io(g, name, result, run):
    before = terminal_counters(g)
    value = run()
    after = terminal_counters(g)
    result[name + "_counters"] = {k: after[k] - v for k, v in before.items()}
    return value


def clock_offset(g):
    """Bracket host minus guest monotonic time using one SSH connection."""
    command = ("timeout 10 python3 -u -c 'import sys,time; "
               "[print(time.perf_counter()) for _ in sys.stdin]'")
    lower, upper = [], []
    with subprocess.Popen(g.ssh + [command], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        for _ in range(40):
            start = time.perf_counter()
            proc.stdin.write(b"x\n")
            proc.stdin.flush()
            guest = float(proc.stdout.readline())
            lower.append(start - guest)
            upper.append(time.perf_counter() - guest)
    return max(lower), min(upper)


def listing_phases(bounds, keys, visible, usage, durations):
    # Include drift between the two probes in the reported uncertainty.
    low = min(a for a, _ in bounds)
    high = max(b for _, b in bounds)
    if any(a > b for a, b in bounds):
        raise RuntimeError("inconsistent host and guest clocks")
    offset = (low + high) / 2
    before, after = [], []
    for key, screen, child, elapsed in zip(keys, visible, usage, durations, strict=True):
        pre = 1000 * (child["start_s"] + offset - key)
        before.append(round(pre, 2))
        after.append(round(screen - elapsed - pre, 2))
    return {"offset_bounds_s": bounds, "offset_half_range_ms": round(500 * (high - low), 3),
            "key_to_command_ms": before, "command_end_to_screen_ms": after}


def listing(g, name, result):
    rows = int(g.shell(f"cat {name}.ready"))
    samples = []
    keys = []
    partial = 0
    x, y, w, h = g.layout
    region = (x, y, x + 5*w, y + (rows - 1)*h)

    def digits(frame):
        return hashlib.sha256(frame.crop(region).tobytes()).digest()

    for i in range(11):
        target = (17, 153, 221) if i % 2 == 0 else (237, 91, 63)
        observations = []
        start = time.perf_counter()
        g.qmp("send-key", keys=[{"type": "qcode", "data": "x"}], **{"hold-time": 30})
        while True:
            frame = g.frame()
            elapsed = time.perf_counter() - start
            if frame.getpixel((x + 10*w, y + (rows - 1)*h + h//2)) == target:
                break
            if elapsed > 5:
                raise TimeoutError("ls prompt")
            strip = frame.crop((x, y + h, x + 5*w, y + 2*h))
            if strip.convert("L").getextrema()[1] > 110:
                observations.append((digits(frame), elapsed))
        # Synchronized output can show the finished listing before the prompt.
        final = digits(frame)
        partial += any(data != final for data, _ in observations)
        visible = next((t for data, t in observations if data == final), elapsed)
        keys.append(start)
        samples.append(round(1000 * visible, 2))
        if not g.font.numbered_rows(normalized(frame, g.layout), 10001 - rows, rows):
            frame.save(g.artifacts / f"{name}-error.png")
            raise AssertionError("unexpected visible filenames")
        if i == 10:
            frame.save(g.artifacts / f"{name}.png")
            g.pointer(150, 120, "wheel-up")
            g.pointer(150, 120, "wheel-up", False)
            time.sleep(0.3)
            history = normalized(g.frame(name + "-history"), g.layout)
            if not any(g.font.numbered_rows(history, 10001 - rows - n, rows)
                       for n in range(1, rows + 1)):
                raise AssertionError("unexpected filenames in scrollback")
            g.pointer(150, 120, "wheel-down")
            g.pointer(150, 120, "wheel-down", False)
        g.key("ret")
        time.sleep(0.07)
    result[name + "_samples_ms"] = samples
    result[name + "_ms"] = statistics.median(samples)
    result[name + "_partial"] = partial
    return keys


def scroll_frames(log, start, end):
    """Filter by guest dispatch time. KMS timestamps may use a different clock."""
    flips, events = [], []
    for line in log.splitlines():
        fields = line.split()
        if fields[0] == "BCON_FRAME_US":
            flips.append(int(fields[1]))
        elif fields[0] == "BCON_DRM_FLIP":
            sequence, kms, dispatch = map(int, fields[1:])
            if start <= dispatch <= end:
                events.append({"sequence": sequence, "kms_us": kms, "dispatch_us": dispatch})
    return flips, events


def scanout_stats(events):
    """Single-CRTC scroll run. Never subtract dispatch time from a KMS timestamp."""
    if len(events) < 2 or events[0]["kms_us"] <= 0:
        return {}
    gaps = sorted(b["kms_us"] - a["kms_us"] for a, b in zip(events, events[1:]))
    if gaps[0] <= 0:
        return {}
    stats = {"scroll_flip_p95_ms": gaps[(95 * len(gaps) - 1) // 100] / 1000}
    # A page flip can span several refreshes. Virtual drivers may report
    # sequence zero throughout. Accept a u32 wrap, but reject resets.
    cycles = [(b["sequence"] - a["sequence"]) & 0xffffffff for a, b in zip(events, events[1:])]
    elapsed = events[-1]["kms_us"] - events[0]["kms_us"]
    if elapsed >= 500_000 and all(0 < n < 0x80000000 for n in cycles):
        stats["scroll_scanout_hz"] = round(sum(cycles) * 1_000_000 / elapsed, 3)
    return stats


def key_stages(log):
    stages = {}
    for line in log.splitlines():
        if "IME round trip: " in line:
            us = line.split("IME round trip: ")[1].split()[0]
            stages.setdefault("ime_ms", []).append(int(us) / 1000)
        if "latency: focused PTY bytes " in line:
            stages.setdefault("pty_bytes", []).append(int(line.split()[-1]))
        if "latency: total " in line:
            total = line.split("latency: total ", 1)[1].split()[0]
            stages.setdefault("total_ms", []).append(float(total))
            for part in line.split(" = ", 1)[1].split(" + "):
                stage, elapsed = part.split()[:2]
                if elapsed != "?":
                    stages.setdefault(stage + "_ms", []).append(float(elapsed))
    return stages


def image_key_stages(stages, samples):
    """Pair only complete guest stage sequences with host marker samples."""
    if len(stages.get("total_ms", [])) != len(samples):
        return {}
    return {key: values for key, values in stages.items() if len(values) == len(samples)}


def check_key_frames(log, presses):
    frames = sum(line.startswith("BCON_FRAME_US ") for line in log.splitlines())
    # Each press changes the marker once. Allow an occasional cursor or
    # startup frame, but catch a second swap on most ordinary presses.
    if frames < presses or frames * 2 >= presses * 3:
        raise RuntimeError(f"unexpected {frames} guest frames for {presses} key presses")
    return frames


def latency(g, name, profile=None, *, captures=None):
    if profile is not None:
        offset = int(g.shell("stat -c %s bcon.log"))
    if name == "click":
        g.pointer(380, 280)
    elif name in BURSTS:
        # A Wayland pointer left over from a wheel test can obscure digits.
        g.pointer(1000, 747)
    samples = []
    previews = set()
    for i in range(11 if name in BURSTS else 100):
        target = (17, 153, 221) if i % 2 == 0 else (237, 91, 63)
        start = time.perf_counter()
        if name == "click":
            g.qmp("input-send-event", events=[
                {"type": "btn", "data": {"button": "left", "down": True}}
            ])
        else:
            g.qmp("send-key", keys=[{"type": "qcode", "data": "x"}], **{"hold-time": 30})
        attempts = 0
        while True:
            frame = g.frame()
            elapsed = time.perf_counter() - start
            attempts += 1
            if has_color(frame, target, 1000):
                break
            if elapsed > 5:
                detail = g.shell(f"cat {name}.done 2>/dev/null || true")
                raise TimeoutError(f"No response to {name} sample {i}: {detail}")
        if name == "click":
            g.qmp("input-send-event", events=[
                {"type": "btn", "data": {"button": "left", "down": False}}
            ])
        if name in ("preview", "kittyload"):
            rgb = frame.getpixel((300, 200))
            if rgb in ((255, 0, 0), (0, 0, 255)) and rgb not in previews:
                previews.add(rgb)
                frame.save(g.artifacts / f"{name}-{len(previews)}.png")
        if captures is not None:
            captures.append(attempts)
        samples.append(round(1000 * elapsed, 2))
        time.sleep(0.07)
    frame.save(g.artifacts / f"{name}.png")
    if profile is not None:
        # Exclude the Return key used to release the worker after the samples.
        log = g.shell(f"tail -c +{offset + 1} bcon.log")
        if name in ("kittyload", "preview"):
            # Background frames make the idle one-frame-per-key check invalid.
            profile[name + "_key_stages"] = image_key_stages(key_stages(log), samples)
        else:
            profile["key_stages"] = key_stages(log)
            if profile.get("frame_timing"):
                profile["key_frames"] = check_key_frames(log, len(samples))
            if profile.get("first_ime_ms") is not None:
                count = len(profile["key_stages"].get("ime_ms", []))
                if count != len(samples):
                    raise RuntimeError(f"fcitx5 handled {count}/{len(samples)} key presses")
    g.key("ret")
    if name in ("preview", "kittyload") and len(previews) != 2:
        raise RuntimeError(f"did not observe both {name} colors")
    return samples


def burst_rows(image, font, name, rows):
    # Skip the first row (marker) and the last (cursor). Check that
    # ASCII digits and wide clusters occupy their expected columns.
    if name == "regionburst" and font.find(image, "HEADER", [0]) != (25, 0):
        return False
    for y in range(1, rows - 1):
        if name in ("burst", "regionburst"):
            if font.find(image, "0123456789" * 7, [y]) != (0, y):
                return False
        elif name == "cjkburst":
            if font.find(image, "日本語", [y]) != (0, y) or font.find(image, "Rust", [y]) != (55, y):
                return False
        else:
            if font.find(image, "output", [y]) != (27, y):
                return False
            for col in (6, 15, 19, 23):
                x, top = 8 + 10 * col, 8 + 20 * y
                icon = image.crop((x, top, x + 20, top + 20))
                # Average away LCD subpixel fringes on monochrome text.
                colors = icon.resize((5, 5), Image.Resampling.BOX).getcolors()
                if sum(n for n, rgb in colors if max(rgb) - min(rgb) > 50) < 3:
                    return False
    return rows > 2


def margins_clear(image, layout, cols):
    # The ready fixture clears to black and has no text at either edge.
    left, _, cell_width, _ = layout
    right = left + cols * cell_width
    return not any(image.crop((x, 0, end, image.height)).getbbox()
                   for x, end in ((0, left), (right, image.width)) if end > x)


def grid_lines(image, layout):
    x, y, w, h = layout
    ink = image.convert("L")

    # Search for a continuous stroke near the center of each cell.
    def continuous(lines):
        return any(ink.crop(box).getextrema()[0] > 65 for box in lines)

    left, top = x + w // 2, y + h // 2
    for row in (0, 2, 4):
        if not continuous(
            (left + 1, v, left + 10 * w - 1, v + 1)
            for v in range(top + row * h - 2, top + row * h + 3)
        ):
            return False
    for col in (0, 5, 10):
        if not continuous(
            (u, top + 1, u + 1, top + 4 * h - 1)
            for u in range(left + col * w - 2, left + col * w + 3)
        ):
            return False
    return True


def snapshot(g, label, check, timeout=4):
    end = time.monotonic() + timeout
    while True:
        image = g.frame()
        match = check(image)
        if match or time.monotonic() > end:
            image.save(g.artifacts / (label + ".png"))
            return bool(match)
        time.sleep(0.15)


def normalized(im, layout):
    # Match the guest-specific calibration using the same cell coordinates as
    # the bcon-only reader. Keep the original display PNGs for inspection.
    x, y, w, h = layout
    grid = Image.new("RGB", (1024, 816))
    grid.paste(im.crop((x, y, x + 100 * w, y + 40 * h)).resize((1000, 800)), (8, 8))
    return grid


def calibrate(g, layout):
    command(g, "alphabet")
    g.shell("timeout 5 sh -c 'until test -f alphabet.ready; do sleep .1;done'")
    time.sleep(0.25)
    im = g.frame("alphabet")
    g.key("ret")
    finish(g, "alphabet")
    return Font(normalized(im, layout))


def interact(g, name):
    time.sleep(0.85)
    if name in ("mpv", "video"):
        ok = snapshot(g, name, lambda im: bars(im, large=True))
        g.keys("shift+dot" if name == "mpv" else "dot")
        changed = snapshot(g, name + "-next", lambda im: bars(im, True, True))
        g.keys("shift+comma" if name == "mpv" else "spc")
        restored = snapshot(g, name + "-return", lambda im: bars(im, large=True))
        ok = ok and changed and restored
    elif name == "yazi":

        def preview(im):
            return im.crop((620, 18, 1010, 250))

        ok = snapshot(g, name, lambda im: bars(preview(im)))
        g.keys("j j j j")
        swapped = snapshot(g, name + "-last", lambda im: bars(preview(im), True))
        g.keys("k")
        time.sleep(0.45)
        text = g.frame(name + "-text")
        cleared = not bars(preview(text), True) and g.font.find(
            normalized(text, g.layout), "preview"
        )
        g.keys("g g")
        restored = snapshot(g, name + "-return", lambda im: bars(preview(im)))
        ok = ok and swapped and cleared and restored
    elif name == "casty":
        ok = snapshot(g, name, lambda im: has_color(im, (237, 91, 63), 2000), 12)
        g.pointer(80, 50, "left")
        g.pointer(80, 50, "left", False)
        g.keys("b c o n ret")
        submitted = snapshot(g, name + "-submit", lambda im: has_color(im, (35, 150, 220), 2000))
        g.keys("alt+left")
        back = snapshot(g, name + "-back", lambda im: has_color(im, (237, 91, 63), 2000))
        ok = ok and submitted and back and "query=bcon" in g.shell("cat http.log")
    else:
        g.frame(name)
        ok = None
        if name == "lazygit":
            g.key("spc")
            time.sleep(0.5)
            g.frame("lazygit-stage")
            staged = g.shell("git -C repo diff --cached --name-only").strip()
            g.key("spc")
            time.sleep(0.5)
            g.frame("lazygit-unstage")
            ok = staged == "sample" and not g.shell("git -C repo diff --cached --name-only")
        if name == "btop":
            g.keys("f b t o p ret")
            time.sleep(0.5)
            im = normalized(g.frame("btop-filter"), g.layout)
            ok = bool(
                g.font.find(im, "btop", range(12, 14)) and g.font.find(im, "btop", range(14, 18))
            )
            g.key("delete")
        if name == "zellij":
            # First launch can take longer than a second under parallel VM load.
            # Sending Ctrl+P to the setup dialog loses the split command.
            def started(im):
                screen = normalized(im, g.layout)
                return g.font.find(screen, "Zellij") and g.font.find(screen, "tester")

            if not snapshot(g, name, started, 12):
                raise TimeoutError("Zellij startup")
            if g.font.find(normalized(g.frame(), g.layout), "Welcome"):
                g.key("esc")
                time.sleep(0.35)
            g.keys("ctrl+p r")

            def split(im):
                # Dark themes can have a low-luminance divider. Require a
                # shell prompt in each half before accepting that layout.
                screen = normalized(im, g.layout)
                if all(g.font.find(screen.crop((x, 0, x + 500, 740)), "tester", range(1, 5))
                       for x in (0, 500)):
                    return True
                pane = im.crop((470, 150, 550, 600)).convert("L")
                return any(pane.crop((x, 0, x + 1, 450)).getextrema()[0] > 50 for x in range(80))

            if not snapshot(g, "zellij-split", split, 8):
                raise TimeoutError("Zellij split")
            g.keys("t o u c h spc p a n e ret")
            time.sleep(0.45)
            ok = bool(g.shell("test -e pane && echo yes || true")) and split(g.frame("zellij-split"))
            g.keys("e x i t ret")
            time.sleep(0.5)
            g.keys("ctrl+c")
    for chord in TUI[name][1]:
        g.key(*chord.split("+"))
    return ok


def edit(g, name, bcon):
    emacs = name == "emacs"
    time.sleep(0.7)
    if bcon and name in ("doom", "emacs"):
        # Sample the visible blink phase on the first character. Keep the
        # whole glyph in the RGB regression comparison.
        x, y, w, h = g.layout

        def cursor_visible(image):
            left, top = (x, y + h) if emacs else (x + 5*w, y)
            row = image.crop((left, top, left + 2*w, top + 1)).convert("L")
            return row.getpixel((0, 0)) > row.getpixel((w, 0)) + 60

        if not snapshot(g, name, cursor_visible, 2):
            raise AssertionError(f"{name} cursor did not appear")
    else:
        g.frame(name)
    g.keys("ctrl+x 2" if emacs else "shift+semicolon s p l i t ret")
    time.sleep(0.4)
    g.keys(("ctrl+s" if emacs else "slash") + " n e e d l e ret")
    time.sleep(0.45)
    search = normalized(g.frame(name + "-search"), g.layout)
    split = g.font.find(search, "target", range(40)) and g.font.find(search, "日本語")
    g.keys("ctrl+x 1 alt+shift+comma" if emacs else "shift+semicolon o n l y ret g g")
    time.sleep(0.25)
    g.keys("a b c" if emacs else "i a b c esc")
    time.sleep(0.25)
    edited = normalized(g.frame(name + "-edit"), g.layout)
    g.keys("ctrl+x ctrl+s ctrl+x ctrl+c" if emacs else "shift+z shift+z")
    return bool(split and g.font.find(edited, "riginal", range(3)))


def touchpad_samples(starts, events):
    """Measure first PTY report per gesture, keeping empty and reversed gestures visible."""
    samples = []
    for i, (start, step) in enumerate(starts):
        end = starts[i + 1][0] if i + 1 < len(starts) else float("inf")
        reports = [(t, code) for t, code in events if start <= t < end]
        expected = 64 if step < 0 else 65
        first_correct = next((t for t, code in reports if code == expected), None)
        samples.append({
            "step": step,
            "first_correct_ms": round((first_correct - start) / 1e6, 3) if first_correct is not None else None,
            "reports": len(reports),
            "wrong_direction": sum(code != expected for _, code in reports),
            "first_ms": round((reports[0][0] - start) / 1e6, 3) if reports else None,
        })
    return samples


def exercise(g, name, layout, result):
    command(g, name)
    ok = None
    if name not in ("probe", "flood", "mixed", "idle"):
        g.shell(
            f"timeout 40 sh -c 'until test -f {name}.ready || test -f {name}.done; do sleep .1;done'"
        )
        if name in RATES:
            result[name] = capture(g, name)
        elif name == "touchpad":
            g.pointer(380, 280)
            output = g.shell("sudo modprobe uinput && sudo python3 touchpad.py response")
            starts = [tuple(map(int, line.split())) for line in output.splitlines()]
            g.key("ret")
        elif name == "keys":
            if result.get("frame_timing"):
                g.key("j")
                time.sleep(.55)
                # Repeated attempts to scroll past the live edge are no-ops.
                g.keys("shift+pgdn shift+pgdn shift+pgdn")
                g.key("k")
                time.sleep(.15)
            g.keys(
                "up down left right home end pgup pgdn delete f1 f5 tab backspace ctrl+a shift+a"
            )
            x, y, w, h = layout
            g.pointer(x + 9 * w + w // 2, y + 4 * h + h // 2)
            g.pointer(x + 9 * w + w // 2, y + 4 * h + h // 2, "left")
            g.pointer(x + 9 * w + w // 2, y + 4 * h + h // 2, "left", False)
            g.pointer(x + 9 * w + w // 2, y + 4 * h + h // 2, "wheel-up")
            g.pointer(x + 9 * w + w // 2, y + 4 * h + h // 2, "wheel-up", False)
            # Leave the pointer outside the geometry sample, even on desktops
            # that keep the I-beam visible while the PTY prints.
            g.pointer(1000, 747)
            g.key("ret")
        elif name in ("bash", "zsh"):
            time.sleep(0.4)
            g.keys("f a l s e ret e c h o spc shift+4 shift+slash ret")
            time.sleep(0.3)
            im = normalized(g.frame(name), layout)
            ok = g.font.find(im, "1", [2]) == (0, 2)
            g.keys("e x i t spc 0 ret")
        elif name in ("listing", "syncls", "buffered", "bdir"):
            trace = name == "listing" and os.getenv("BCON_LISTING_TIMING") == "1"
            if trace:
                initial = clock_offset(g)
            keys = measure_io(g, name, result, lambda: listing(g, name, result))
            if trace:
                bounds = [initial, clock_offset(g)]
            ok = True
        elif name == "scroll":
            seen, result["scroll_poll_ms"] = scroll(g, layout)
            result["scroll_ms"] = seen
            result["updates"] = len(seen)
            if result["version"].startswith("bcon "):
                x, y, w, h = layout
                marker = (x + w * 3, y + h // 2)
                wait_for("scroll clear", lambda: g.frame().getpixel(marker) != (170, 96, 201), 4)
                g.key("ret")
                with Image.open(g.artifacts / "scroll.png") as frame:
                    result["scroll_matches_redraw"] = snapshot(
                        g, "scroll-redraw", lambda im: ImageChops.difference(frame, im).getbbox() is None
                    )
                g.key("ret")
                if not result["scroll_matches_redraw"]:
                    ok = False
                count = int(g.shell("grep -c 'FBO created:' bcon.log || true"))
                if frame.width * frame.height <= 2 * 1024 * 1024 and count < 2:
                    raise RuntimeError("scroll test did not allocate the second framebuffer")
            if 120 not in seen:
                ok = False
        elif name in BURSTS:
            samples = measure_io(g, name, result, lambda: latency(g, name))
            result[name + "_samples_ms"] = samples
            result[name + "_ms"] = statistics.median(samples)
        elif name in ("latency", "typing", "click", "preview", "kittyload"):
            profile = result if name in ("latency", "kittyload", "preview") and result.get("key_timing") else None
            # One more screen capture can move a sample across the p95 boundary.
            captures = [] if name == "click" else None
            samples = latency(g, name, profile, captures=captures)
            if captures is not None:
                result["click_capture_counts"] = captures
            prefix = "" if name == "latency" else name + "_"
            result[prefix + "latency_ms"] = samples
            result[prefix + "median_ms"] = round(statistics.median(samples), 2)
            result[prefix + "p95_ms"] = sorted(samples)[94]
            result[prefix + "p99_ms"] = sorted(samples)[98]
        elif name == "ime":
            g.keys("ctrl+spc n i h o n g o")
            time.sleep(0.45)
            preedit = normalized(g.frame("ime-preedit"), layout)
            g.key("spc")
            time.sleep(0.4)
            conversion = normalized(g.frame("ime-conversion"), layout)
            ok = g.font.find(preedit, "にほんご", [0]) == (7, 0) and g.font.find(
                conversion, "日本語", [0]
            ) == (7, 0)
            g.key("ret")
            time.sleep(0.4)
            if not g.shell("test -f ime.done && echo yes || true"):
                g.keys("ctrl+spc ret")
        elif name in TUI:
            ok = interact(g, name)
        elif name in EDITORS:
            ok = edit(g, name, result["version"].startswith("bcon "))
        else:
            time.sleep(0.25)
            im = g.frame(name)
            if name in ("fastfetch", "starship", "eza", "rg", "delta", "unicode"):
                words = {
                    "fastfetch": ("Debian", "Linux"),
                    "starship": ("master",),
                    "eza": ("colors", "worker"),
                    "rg": ("worker", "def"),
                    "delta": ("before", "after"),
                    "unicode": ("日本語",),
                }
                text = normalized(im, layout)
                ok = all(g.font.find(text, word) for word in words[name])
            elif name == "input":
                g.keys("b c o n")
            elif name in PASTES:
                g.keys("ctrl+shift+v")
                time.sleep(0.25)
                g.frame(name + "-paste")
            elif name == "geometry":
                ok = grid_lines(im, layout)
            elif name in ("sixel", "kitty", "chafa", "timg"):
                limit = 300 if name == "kitty" else 1000
                ok = bars(im, minimum=limit)
            elif name == "style":
                x, y, w, h = layout
                ok = all(
                    im.getpixel((x + i * w + w // 2, y + 5 * h + h // 2))
                    == (3 * i, 255 - 3 * i, 128)
                    for i in range(80)
                )
            g.key("ret")
    info = finish(g, name)
    value = info["value"]
    result["grid"] = info["grid"]
    if name in BURSTS:
        # Use this workload's dimensions even when it ran first.
        with Image.open(g.artifacts / f"{name}.png") as frame:
            ok = burst_rows(normalized(frame, layout), g.font, name, result["grid"][1])
    if name == "scroll" and result.get("frame_timing"):
        start, end = value
        log = g.shell("grep -E '^BCON_(FRAME_US|DRM_FLIP) ' bcon.log || true")
        flips, events = scroll_frames(log, start, end)
        result["scroll_drm_flips"] = events
        result.update(scanout_stats(events))
        result["scroll_retired_us"] = [t - start for t in flips if start <= t <= end]
        result["scroll_retired"] = len(result["scroll_retired_us"])
        if not result["scroll_retired"]:
            raise RuntimeError("no frame timestamps in the guest scroll interval")
    if name in RATES:
        result[name].update(value)
        result[name]["complete"] = complete_playback(name, result[name])
        if name in HD and result[name]["width_px"] != HD[name][0]:
            return "difference"
        if name in ("play30", "shm30") and value.get("kitty_errors"):
            return "difference"
        if name == "hda60" and not valid_audio(result[name]):
            return "difference"
        if name in ("av60", "hda60") and not value.get("mpv", {}).get("av_samples"):
            return "difference"
        return "measured" if result[name]["seen"] and not value["status"] else "difference"
    if name == "keys":
        if result.get("frame_timing"):
            value, start, end = value
            log = g.shell("grep '^BCON_FRAME_US ' bcon.log || true")
            flips, _ = scroll_frames(log, start, end)
            count = sum(start <= t <= end for t in flips)
            result["hidden_key_frames"] = count
            if not flips or count:
                raise RuntimeError(f"hidden cursor input caused {count} frames")
        result["keys"] = value
        ok = value == (
            "\033[A\033[B\033[D\033[C\033[H\033[F\033[5~\033[6~\033[3~\033OP\033[15~\t\x7f\x01A"
            "\033[<0;10;5M\033[<0;10;5m\033[<64;10;5M"
        )
    if name == "probe":
        if result.get("frame_timing"):
            log = g.shell("grep '^BCON_FRAME_US ' bcon.log || true")
            frames = {}
            for kind in ("query", "state", "xterm", "hidden", "stationary", "sync", "transmit", "delete", "missing", "animation", "registry", "erase", "repeat", "crop", "unchanged", "replace"):
                start, end, elapsed = value.pop(kind + "_frames")
                flips, _ = scroll_frames(log, start, end)
                result[kind + "_us"] = elapsed
                frames[kind] = sum(start <= t <= end for t in flips)
                result[kind + "_frames"] = frames[kind]
            if not flips or any(frames.values()):
                raise RuntimeError(f"PTY probe frames {frames} ({len(flips)} frame timestamps)")
        result["cursor"] = value
        ok = [value[k] for k in ("cursor", "save", "origin", "alternate")] == [
            [7, 7],
            [3, 9],
            [11, 2],
            [3, 6],
        ]
    if name == "touchpad":
        samples = result["touchpad_samples"] = touchpad_samples(starts, value)
        ok = len(samples) == 40 and all(s["reports"] and not s["wrong_direction"] for s in samples)
        for step in (4, 12):
            group = [s for s in samples if abs(s["step"]) == step]
            result[f"touchpad_{step}_reports"] = sum(s["reports"] for s in group)
            times = sorted(s["first_ms"] for s in group if s["reports"])
            if len(times) == 20:
                result[f"touchpad_{step}_median_ms"] = round(statistics.median(times), 2)
                result[f"touchpad_{step}_p95_ms"] = times[18]
    if name in ("click", "typing"):
        result[name + "_lines_s"] = value
    if name == "idle":
        result["idle_cpu_pct"] = value
    if name in ("preview", "kittyload"):
        result[name + "_rate"] = value
    if name in ("listing", "syncls", "buffered", "bdir"):
        if name == "syncls":
            result["drain_samples_ms"] = value["drain"]
            result["drain_ms"] = statistics.median(value["drain"])
        if trace:
            result["listing_phases"] = listing_phases(
                bounds, keys, result["listing_samples_ms"], value["usage"], value["durations"])
        result[name + "_child_usage"] = value["usage"]
        result[name + "_process_ms"] = value["durations"]
        result[name + "_process_median_ms"] = statistics.median(value["durations"])
    if name == "mixed":
        result["mixed"] = value
        for kind, samples in value.items():
            result[kind + "_ms"] = statistics.median(samples)
        result["rss_after_mixed_kib"] = int(g.shell("ps -p $(cat terminal.pid) -o rss="))
    if name == "flood":
        result["rss_after_flood_kib"] = int(g.shell("ps -p $(cat terminal.pid) -o rss="))
        result["flood_ms"] = value
        result["parse_ms"] = round(statistics.median(value), 2)
    if name in PASTES:
        ok = g.shell(f"cat {name}.received") == PASTES[name]
    if name == "input":
        ok = g.shell("cat input.received") == "bcon"
    if name in EDITORS:
        ok = g.shell("cat edit.txt") == "abc" + DOCUMENT and ok
    if name == "ime":
        result["ime"] = value
        ok = value == "日本語" and ok
    if name == "ucs":
        data = g.shell("cat width.json")
        (g.artifacts / "width.json").write_text(data)
        data = json.loads(data)
        wide = data["test_results"]["unicode_wide_results"][data["unicode_version"]]
        result["width"] = [wide["n_errors"], wide["n_total"]]
        ok = wide["n_errors"] == 0 and wide["n_total"] > 0
        if result["version"].startswith("bcon "):
            with Image.open(g.artifacts / "ucs-after.png") as cleared:
                result["ucs_margins_clear"] = margins_clear(cleared, layout, result["grid"][0])
            ok = ok and result["ucs_margins_clear"]
    if ok is None:
        return "measured" if name in ("latency", "typing", "click", "preview", "kittyload", "flood", "mixed", *BURSTS, "idle", "scroll") else "review"
    return "pass" if ok else "difference"


def memory_kib(g, *, pid=None):
    """Split resident pages by mapping for repeated workload diagnostics."""
    totals = {}
    # The main heap is only part of anonymous memory. Secondary arenas,
    # thread stacks and private mappings can all grow independently.
    target = "$(cat terminal.pid)" if pid is None else int(pid)
    snapshot = g.shell(f"pid={target}\n" + r"""
cat /proc/$pid/smaps_rollup
awk -v exe="$(readlink /proc/$pid/exe)" '
    /^[0-9a-f]+-/ {
        heap = ($NF == "[heap]")
        group = "Other"
        if (heap) group = "Heap"
        else if ($6 == exe) group = "Executable"
        else if ($6 ~ /\/libLLVM/) group = "LLVM"
        else if ($6 ~ /\/(libgallium|libEGL|libGL|libgbm|libdrm|libvulkan|[^/]+_dri\.so)/) group = "Graphics"
        else if ($6 ~ /\.(ttf|ttc|otf)$/) group = "Fonts"
        else if ($6 ~ /\.so(\.|$)/) group = "Libraries"
        else if (NF == 5) group = "Anonymous"
    }
    /^Rss:/ { resident[group] += $2 }
    /^Pss:/ { proportional[group] += $2 }
    /^Private_(Clean|Dirty):/ { private_kib[group] += $2 }
    heap && /^Rss:/ { rss += $2 }
    heap && /^Size:/ { size += $2 }
    heap && /^AnonHugePages:/ { huge += $2 }
    END {
        for (g in resident)
            print "Mapping:", g, resident[g], proportional[g]+0, private_kib[g]+0
        print "Heap_Rss:", rss + 0, "kB"
        print "Heap_Size:", size + 0, "kB"
        print "Heap_AnonHugePages:", huge + 0, "kB"
    }
' /proc/$pid/smaps""")
    for line in snapshot.splitlines():
        key, _, value = line.partition(":")
        if key == "Mapping":
            group, rss, pss, private = value.split()
            totals["Mapping_" + group] = {"rss": int(rss), "pss": int(pss), "private": int(private)}
        if key in ("Rss", "Pss", "Pss_Anon", "Pss_File", "Pss_Shmem", "Private_Dirty", "Swap",
                   "Heap_Rss", "Heap_Size", "Heap_AnonHugePages"):
            totals[key] = int(value.split()[0])
    return totals


def pooled_latency(rows, cycles):
    """Keep the same nearest-rank percentiles as the single 100-event cases."""
    groups = {}
    count = 0
    for count, row in enumerate(rows, 1):
        if row.get("cycles_completed") != count:
            return {}
        for case in ("latency", "typing", "click", "preview", "kittyload"):
            key = "latency_ms" if case == "latency" else case + "_latency_ms"
            if len(row.get(key, [])) == 100:
                groups.setdefault(case, []).extend(row[key])
    if count != cycles:
        return {}
    result = {}
    for case, values in groups.items():
        if len(values) == 100 * cycles:
            values.sort()
            result[case] = dict(samples=len(values), median_ms=round(statistics.median(values), 2),
                                p95_ms=values[95 * cycles - 1], p99_ms=values[99 * cycles - 1])
    return result


def evaluate(term, cases, directory, warm, cycles=1, virgl=False, mpv_path=None):
    path = directory / term
    path.mkdir()
    result = {"cases": {}}
    stage = "boot"
    try:
        display = (2048, 1152) if set(cases).intersection(HD) else (1024, 768)
        base = EXTRA_GUI if term in EXTRA_TERMS else GUI
        if term == "tabby":
            base = TABBY_GUI
            result["tabby_sha256"] = TABBY_SHA
        if term == "rio":
            base = RIO_GUI
        with machine(path, base=base, display=display, virgl=virgl, audio="hda60" in cases) as g:
            if virgl:
                g.shell("touch virgl")
                result["virgl_capture"] = True
            if "bdir" in cases:
                g.shell("cat > bdir && chmod +x bdir", (ROOT / "scripts/bdir").read_bytes())
            layout = upload(g, term, result, warm)
            result["layout"] = layout
            result["kvm"] = g.qmp("query-kvm")["enabled"]
            result.update(json.loads(g.shell("cat info.json")))
            result["version"] = g.shell(
                {
                    "bcon": "./bcon --version",
                    "rio": "rio --version",
                    "tabby": "cat tabby.version",
                    "foot": foot_command() + " --version",
                    "alacritty": "alacritty --version",
                    "kitty": kitty_command() + " --version",
                    "ghostty": "ghostty +version",
                    "wezterm": "./squashfs-root/AppRun --version",
                }[term]
                + " | head -1"
            ).strip()
            if any(case in RATES for case in cases):
                player = "mpv"
                if mpv_path is not None:
                    data = mpv_path.read_bytes()
                    result["mpv_sha256"] = hashlib.sha256(data).hexdigest()
                    g.shell("cat > mpv-test && chmod +x mpv-test", data)
                    player = "./mpv-test"
                result["mpv_version"] = g.shell(f"{player} --version").splitlines()[0]
            result["renderer"] = g.shell(
                "grep -i -m1 'renderer:' bcon.log || true"
            ).strip()
            if virgl:
                renderer = result["renderer"].lower()
                if "virgl" not in renderer or any(t in renderer for t in ("llvmpipe", "softpipe", "swrast")):
                    raise RuntimeError(f"GPU acceleration unavailable ({renderer})")
            memory = memory_kib(g)
            result["initial_memory_kib"] = memory
            result["rss_kib"] = memory["Rss"]
            result["pss_kib"] = memory["Pss"]
            if term == "rio":
                result["renderer"] = g.shell(
                    "grep -o -m1 '/[^ ]*libvulkan_[^ ]*' /proc/$(cat terminal.pid)/maps || true"
                ).strip()
            if term == "bcon" and os.getenv("BCON_STARTUP_TIMING") == "1":
                log = g.shell("grep '^BCON_STARTUP_US ' bcon.log || true")
                stages = {}
                for line in log.splitlines():
                    _, stage, elapsed = line.split()
                    stages[stage] = int(elapsed)
                if "submitted" not in stages or "retired" not in stages:
                    raise RuntimeError("missing first frame timing")
                result["startup_us"] = stages
                print("bcon startup_us", stages, flush=True)
            g.layout = layout
            g.font = calibrate(g, layout)
            if result.get("key_timing"):
                # The alphabet screen is dismissed with the first physical key.
                initial = key_stages(g.shell("grep -m1 'IME round trip:' bcon.log || true"))
                if initial.get("ime_ms"):
                    result["first_ime_ms"] = initial["ime_ms"][0]
                elif "ime" in cases:
                    raise RuntimeError("fcitx5 missed the calibration key")
                result["preload_mozc"] = bool(g.shell(
                    "grep -m1 'IME: requested Mozc preload' bcon.log || true"
                ).strip())
            start = time.monotonic()
            for cycle in range(1, cycles + 1):
                if cycle > 1:
                    # Keep the live PTY, scrollback, fonts and image caches.
                    # Remove only the prior worker handshakes.
                    g.shell("rm -f " + " ".join(f"{c}.ready {c}.done" for c in cases))
                for stage in cases:
                    status = exercise(g, stage, layout, result)
                    if cycles > 1:
                        result.setdefault("memory_kib", {})[stage] = memory_kib(g)
                    result["cases"][stage] = status
                    print(term, stage, status, flush=True)
                    (path / "result.json").write_text(json.dumps(result, indent=2))
                if cycles > 1:
                    result["cycles_completed"] = cycle
                    result["elapsed_s"] = round(time.monotonic() - start, 2)
                    result["cycle_rss_kib"] = int(g.shell("ps -p $(cat terminal.pid) -o rss="))
                    with (path / "cycles.jsonl").open("a") as log:
                        print(json.dumps(result), file=log)
                    print(term, "cycle", cycle, "RSS KiB", result["cycle_rss_kib"], flush=True)
                    if "difference" in result["cases"].values():
                        break
        if (cycles > 1 and result.get("cycles_completed") == cycles
                and any(k.endswith("latency_ms") for k in result)):
            with (path / "cycles.jsonl").open() as log:
                pooled = pooled_latency(map(json.loads, log), cycles)
            if pooled:
                result["pooled_latency"] = pooled
    except Exception as error:  # noqa: BLE001 - keep results for the other guests
        result["error"] = f"{stage}: {error}"
        (path / "error.log").write_text(traceback.format_exc())
        print(term, result["error"], flush=True)
    (path / "result.json").write_text(json.dumps(result, indent=2))
    return result


def timing_gap(results, key, jobs):
    """Show elapsed time against the fastest peer only for complete sequential data."""
    # Drain bypasses the terminal. Touchpad delays depend on how much
    # motion each client consumes per wheel report.
    if key == "drain_ms" or key.startswith("touchpad_"):
        return ""
    if jobs != 1 or "bcon" not in results or len(results) < 2 or not key.endswith("_ms"):
        return ""
    prefix = key.split("_", 1)[0]
    case = {
        "parse": "flood", "ansi": "mixed", "cjk": "mixed", "emoji": "mixed",
        "median": "latency", "p95": "latency", "p99": "latency",
    }.get(prefix, prefix)
    if any(r.get("cases", {}).get(case) in ("difference", "error") for r in results.values()):
        return ""
    values = {term: result.get(key) for term, result in results.items()}
    if any("error" in r for r in results.values()) or not all(
        isinstance(v, (int, float)) and v > 0 for v in values.values()
    ):
        return ""
    elapsed = values.pop("bcon")
    peer = min(values, key=values.get)
    change = 100 * (elapsed / values[peer] - 1)
    return f" · bcon {change:+.1f}% vs {peer}"


def report(directory, results, cases, jobs):
    terms = list(results)
    rows = []
    first_memory = {}
    for term, result in results.items():
        if result.get("cycles_completed", 0) >= 2:
            with (directory / term / "cycles.jsonl").open() as log:
                first_memory[term] = json.loads(next(log))["memory_kib"]

    def row(title, values, metric=False):
        scale = max((v for v in values if isinstance(v, (int, float))), default=0) if metric else 0
        cells = []
        for value in values:
            style = ""
            if scale and isinstance(value, (int, float)):
                style = f' style="--size:{100 * value / scale:.2f}%"'
            tag = value if value in ("pass", "difference", "error") else ""
            cells.append(f'<td class="{tag}"{style}>{escape(str(value))}</td>')
        label = escape(title)
        if any((directory / t / (title + ".png")).exists() for t in terms):
            label = f'<a href="#{label}">{label}</a>'
        rows.append(f"<tr><th>{label}</th>{''.join(cells)}</tr>")

    for key, title in (
        ("version", "Version"),
        ("display", "Display pixels"),
        ("grid", "Columns, rows"),
        ("mpv_sha256", "Custom mpv SHA-256"),
        ("renderer", "Renderer log"),
        ("virgl_capture", "GPU readback enabled"),
        ("term", "TERM"),
        ("kvm", "KVM"),
        ("warm", "Relaunch"),
        ("preload_mozc", "Early Mozc load requested"),
        ("first_ime_ms", "First fcitx5 key request (ms)"),
        ("key_frames", "Guest frames during 100 key presses"),
        ("visible_ms", "Launch signal to visible marker (ms)"),
        *((f"{case}_{stat}_ms", f"{title} during scroll, {stat} (ms)")
          for case, title in (("typing", "Key"), ("click", "Click"))
          for stat in ("median", "p95", "p99")),
        *((f"{case}_process_median_ms", f"{case} command duration in guest (ms)")
          for case in ("listing", "syncls", "buffered", "bdir")),
        ("drain_ms", "ls to separate PTY reader in guest (ms)"),
        ("syncls_ms", "10k files with synchronized display (ms)"),
        ("syncls_partial", "Partial synchronized listings / 11"),
        ("listing_ms", "10k files to visible listing (ms)"),
        ("listing_partial", "Partial listings observed / 11"),
        ("buffered_ms", "10k files buffered (ms)"),
        ("buffered_partial", "Partial buffered listings / 11"),
        ("bdir_ms", "10k files via bdir (ms)"),
        ("bdir_partial", "Partial bdir listings / 11"),
        *((f"touchpad_{step}_{stat}_ms", f"Two-finger {step / 10} mm/sample to PTY, {stat} (ms)")
          for step in (4, 12) for stat in ("median", "p95")),
        *((f"touchpad_{step}_reports", f"Wheel reports over 20 gestures at {step / 10} mm/sample")
          for step in (4, 12)),
        ("typing_lines_s", "Rows/s during typing"),
        ("click_lines_s", "Rows/s during clicks"),
        ("startup_ms", "Launch to PTY worker (ms)"),
        ("idle_cpu_pct", "Terminal idle CPU (% of one core)"),
        ("cycles_completed", "Cycles in one terminal"),
        ("cycle_rss_kib", "Final cycle RSS (KiB)"),
        ("rss_kib", "Terminal RSS (KiB)"),
        ("pss_kib", "Terminal PSS (KiB)"),
        ("rss_after_flood_kib", "Terminal RSS after bursts (KiB)"),
        ("median_ms", "Key to QMP frame, median (ms)"),
        ("p95_ms", "Key to QMP frame, p95 (ms)"),
        ("p99_ms", "Key to QMP frame, p99 (ms)"),
        ("kittyload_rate", "Kitty frames sent per second"),
        ("kittyload_median_ms", "Key during Kitty transfer, median (ms)"),
        ("kittyload_p95_ms", "Key during Kitty transfer, p95 (ms)"),
        ("preview_rate", "Sixel previews sent per second"),
        ("preview_median_ms", "Key during Sixel preview, median (ms)"),
        ("preview_p95_ms", "Key during Sixel preview, p95 (ms)"),
        ("updates", "Scroll updates seen / 120"),
        ("scroll_retired", "Guest presentations retired during scroll"),
        ("scroll_flip_p95_ms", "KMS interval between flips, p95 (ms)"),
        ("scroll_scanout_hz", "KMS refresh rate during scroll (Hz)"),
        ("parse_ms", "10,000 lines to cursor reply (ms)"),
        *((kind + "_ms", f"10,000 {kind} lines to cursor reply (ms)") for kind in ("ansi", "cjk", "emoji")),
        ("rss_after_mixed_kib", "RSS after mixed output (KiB)"),
        ("cjkburst_ms", "Key to marker after 10,000 Japanese lines (ms)"),
        ("emojiburst_ms", "Key to marker after 10,000 emoji lines (ms)"),
        ("regionburst_ms", "Key to marker after 10,000 lines below a fixed header (ms)"),
        ("burst_ms", "Key to displayed marker after 10,000 lines (ms)"),
        ("width", "Wide differences, tested"),
        ("ime", "Mozc commit"),
    ):
        if any(key in r for r in results.values()):
            row(
                title + timing_gap(results, key, jobs),
                [
                    repr(r[key]) if key == "ime" and key in r else r.get(key, "—")
                    for r in results.values()
                ],
                metric=key.endswith(("_ms", "_pct", "_kib")) or key == "updates",
            )
    memory = [r.get("initial_memory_kib", {}) for r in results.values()]
    for group in ("Executable", "Heap", "Anonymous", "LLVM", "Graphics", "Fonts", "Libraries", "Other"):
        mappings = [m.get("Mapping_" + group) for m in memory]
        if any(mappings):
            row(f"{group} mappings · RSS / PSS / private (KiB)",
                [f"{m['rss']} / {m['pss']} / {m['private']}" if m else "—" for m in mappings])
    for case in ("listing", "syncls", "buffered", "bdir", *BURSTS):
        samples = [r.get(case + "_child_usage", []) for r in results.values()]
        if any(samples):
            for key in ("user_ms", "system_ms", "voluntary", "involuntary"):
                row(f"{case} · child {key}, median",
                    [statistics.median(v[key] for v in group) if group else "—" for group in samples])
        counters = [r.get(case + "_counters", {}) for r in results.values()]
        if any(counters):
            for key in ("syscr", "voluntary_ctxt_switches", "nonvoluntary_ctxt_switches"):
                row(f"{case} · {key} over 11 runs", [c.get(key, "—") for c in counters])
    for key, values in results.get("bcon", {}).get("key_stages", {}).items():
        row(f"bcon key · {key}, median ({len(values)} samples)",
            [statistics.median(values) if term == "bcon" else "—" for term in results])
    phases = [r.get("listing_phases", {}) for r in results.values()]
    if any(phases):
        for key in ("key_to_command_ms", "command_end_to_screen_ms"):
            row(f"listing · estimated {key}, median",
                [statistics.median(p[key]) if p else "—" for p in phases])
        row("listing · clock offset half range (ms)", [p.get("offset_half_range_ms", "—") for p in phases])
    for stage in results.get("bcon", {}).get("startup_us", {}):
        row(f"Startup · {stage} (µs from start)",
            [r.get("startup_us", {}).get(stage, "—") for r in results.values()])
    for case in cases:
        pooled = [r.get("pooled_latency", {}).get(case) for r in results.values()]
        if any(pooled):
            for key, label in (("samples", "samples"), ("median_ms", "median (ms)"),
                               ("p95_ms", "p95 (ms)"), ("p99_ms", "p99 (ms)")):
                row(f"{case} · all cycles · {label}", [p[key] if p else "—" for p in pooled])
        if first_memory:
            for key, label in (("Rss", "RSS"), ("Heap_Size", "heap size"),
                               ("Heap_Rss", "heap RSS"), ("Heap_AnonHugePages", "heap huge pages")):
                values = []
                for term, result in results.items():
                    start = first_memory.get(term, {}).get(case, {}).get(key)
                    end = result.get("memory_kib", {}).get(case, {}).get(key)
                    values.append(f"{start:,} → {end:,}" if None not in (start, end) else "—")
                row(f"{case} · {label}, first → last (KiB)", values)
        if case in RATES:
            row(f"{case} · complete playback", [r.get(case, {}).get("complete", "—") for r in results.values()])
            for key, label in (("seen", f"frames seen / {RATES[case] * SECONDS}"), ("width_px", "width (px)"),
                               ("median_gap_ms", "median gap (ms)"), ("p95_gap_ms", "p95 gap (ms)"),
                               ("max_gap_ms", "max gap (ms)"), ("poll_p95_ms", "p95 sample interval (ms)"),
                               ("poll_max_ms", "maximum sample interval (ms)")):
                row(f"{case} · {label}", [r.get(case, {}).get(key, "—") for r in results.values()])
            for key in ("frame-drop-count", "decoder-frame-drop-count", "vo-delayed-frame-count"):
                row(f"{case} · mpv {key}", [r.get(case, {}).get("mpv", {}).get(key, "—") for r in results.values()])
            if case == "hda60":
                row("HDA minus displayed frame (ms)", [r.get(case, {}).get("audio_minus_video_ms", "—")
                                                       for r in results.values()])
            if case in ("av60", "hda60"):
                for key in ("av_samples", "max_abs_av_ms"):
                    row(f"{case} · mpv {key}", [r.get(case, {}).get("mpv", {}).get(key, "—") for r in results.values()])
            stages = [r.get(case, {}).get("stages_us", {}) for r in results.values()]
            for stage in dict.fromkeys(k for group in stages for k in group):
                samples = [group.get(stage) for group in stages]
                row(f"{case} · {stage} median / p95 (µs)",
                    [f"{s['median']} / {s['p95']}" if s else "—" for s in samples])
            row(f"{case} · bcon decodes including padding / {RATES[case] * (SECONDS + 1)}",
                [r.get(case, {}).get("kitty_decodes", "—") for r in results.values()])
            for key in ("kitty_errors", "shm_open_errors"):
                if any(key in r.get(case, {}) for r in results.values()):
                    row(f"{case} · bcon {key}", [r.get(case, {}).get(key, "—") for r in results.values()])
            strips = []
            for r in results.values():
                data = r.get(case, {})
                seen = {i for i, _ in data.get("frames", [])}
                marks = "".join(f'<rect x="{i}" width="1" height="10"/>' for i in sorted(seen))
                strips.append(f'<td><svg width="100%" height="15" preserveAspectRatio="none" '
                              f'style="background:#753d2b;fill:#64dbb3" viewBox="0 0 {RATES[case]*SECONDS} 10">'
                              f'{marks}</svg></td>' if data else "<td>—</td>")
            rows.append(f'<tr><th>{case} · observed frames in green</th>{"".join(strips)}</tr>')
        row(case, [r["cases"].get(case, "—") for r in results.values()])
    for key in dict.fromkeys(k for r in results.values() for k in r.get("cursor", {})):
        row("CPR · " + key, [r.get("cursor", {}).get(key, "—") for r in results.values()])
    errors = "".join(
        f'<p><a href="{term}/error.log">{term} interrupted</a></p>'
        for term, r in results.items()
        if "error" in r
    )
    columns = "".join(f'<th><a href="{term}/result.json">{term}</a></th>' for term in terms)
    names = sorted(
        {
            p.stem
            for t in terms
            for p in (directory / t).glob("*.png")
            if not p.stem.endswith("-after")
        }
    )
    figures = []
    for name in names:
        group = []
        for term in terms:
            path = f"{term}/{name}.png"
            img = (
                f'<a href="{path}"><img loading="lazy" src="{path}"></a>'
                if (directory / path).exists()
                else "No frame"
            )
            group.append(f"<figure><figcaption>{term}</figcaption>{img}</figure>")
        figures.append(
            f'<section id="{name}"><h3>{name} · <a href="#checks">Back to checks</a></h3><div>{"".join(group)}</div></section>'
        )
    links = " ".join(f'<a href="#{name}">{name}</a>' for name in names)
    note = (
        "Concurrent runs share host resources. Run --bench separately for timing."
        if jobs > 1
        else "Guests ran sequentially."
    )
    (directory / "index.html").write_text(f"""<!doctype html><meta charset="utf-8">
<title>bcon · Terminal comparison</title>
<style>
td{{font-variant-numeric:tabular-nums;background:linear-gradient(90deg,#224965 var(--size,0%),transparent 0)}}
body{{font:16px system-ui;background:#10151c;color:#e0edf3;margin:3vw}}
table{{width:100%;border-collapse:collapse}}th,td{{text-align:left;padding:.4em;border-bottom:1px solid #33404c}}
thead{{position:sticky;top:0;background:#182430}}.pass{{color:#64dbb3}}.difference{{color:#ffbe75}}
a{{color:#87cfff}}div{{display:grid;grid-template-columns:1fr 1fr;gap:1em}}
figure{{margin:0}}img{{width:100%}}p,nav{{max-width:85ch;line-height:1.6}}nav a{{margin-right:.5em}}
</style><h1>Terminal comparison</h1><p>QEMU · bcon on DRM/KMS · Wayland clients on Weston.
{note} <a href="result.json">Run data</a></p>{errors}
<p>Pass checks the indicated operation. Difference means the fixture expectation was not met in this setup.
Review requires visual inspection. Measured records a value without a threshold.
Key timings include display sampling and compositor overhead. Virgl captures also include GPU readback. RSS excludes separate processes such as Weston.
Blue bars show values relative to the largest measurement in each row.
Signed percentages compare bcon elapsed time with the fastest other terminal in this run.
Negative values mean less time.
CPR measures cursor position, not glyph availability.</p>
<table id="checks"><thead><tr><th>Check</th>{columns}</tr></thead><tbody>{"".join(rows)}</tbody></table>
<h2>Display captures</h2><nav>{links}</nav>{"".join(figures)}""")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reverse-even", action="store_true", help="reverse the terminal order in even rounds")
    parser.add_argument("--term", nargs="+", choices=TERMS, default=DEFAULT_TERMS)
    group = parser.add_mutually_exclusive_group()
    optional_timing = ("preview", "kittyload", "touchpad", "regionburst")
    group.add_argument("--only", nargs="+", choices=CASES, default=[c for c in CASES if c not in (*HD, "av60", "hda60", *SHARED, "opostoff60", *optional_timing)])
    timing = ("idle", "latency", "typing", "click", "scroll", "listing", "syncls", "buffered", "bdir", "flood", "burst", "mixed", "cjkburst", "emojiburst")
    group.add_argument("--playback", action="store_const", const=("play30", "play60", "small60"), dest="only")
    group.add_argument("--bench", action="store_const", const=timing, dest="only")
    group.add_argument(
        "--functional",
        action="store_const",
        const=[c for c in CASES if c not in timing and c not in RATES and c not in optional_timing],
        dest="only",
    )
    parser.add_argument("--jobs", type=int, choices=range(1, 5), default=1)
    parser.add_argument("--cycles", type=int, default=1, help="repeat timing cases in the same terminal")
    parser.add_argument("--repeat", type=int, default=1, help="fresh overlays per round")
    parser.add_argument(
        "--strict", action="store_true", help="also fail on differences in reference terminals"
    )
    parser.add_argument("--warm", action="store_true", help="relaunch bcon in the same guest")
    parser.add_argument("--virgl", action="store_true", help="offscreen GPU scanout with SDL readback")
    parser.add_argument("--mpv-shm-fix", action="store_true",
                        help="build and use mpv 0.40.0 with exclusive Kitty frame ownership")
    parser.add_argument("--require-playback", action="store_true",
                        help="fail on lost or reordered counters, drops or gaps over two periods")
    args = parser.parse_args()
    if args.require_playback and (set(args.only).difference(RATES) or args.cycles > 1):
        parser.error("--require-playback needs playback cases only, use --repeat for multiple runs")
    if args.mpv_shm_fix and set(args.only).difference(SHARED):
        parser.error("--mpv-shm-fix requires only shared-memory cases")
    if "hda60" in args.only and args.cycles > 1:
        parser.error("use --repeat for a fresh HDA recording")
    if "hda60" in args.only and not args.virgl:
        parser.error("hda60 requires --virgl for timestamped display swaps")
    if args.virgl and args.term != ["bcon"]:
        parser.error("--virgl requires --term bcon")
    if set(args.only).intersection(HD) and set(args.only).difference(HD):
        parser.error("run HD playback separately on the larger display")
    if args.warm and args.term != ["bcon"]:
        parser.error("--warm requires --term bcon")
    if args.jobs > 1 and any(c in timing or c in RATES or c in optional_timing for c in args.only):
        parser.error("use --functional for parallel runs, or --jobs 1 for timing")
    if args.cycles < 1:
        parser.error("cycles must be positive")
    if args.cycles > 1 and set(args.only) - {*timing, *RATES, *optional_timing}:
        parser.error("use --cycles with --bench, --playback or individual timing cases")
    if args.repeat < 1:
        parser.error("repeat must be positive")
    prepare()
    if set(args.term).intersection(EXTRA_TERMS):
        prepare_extra()
    if "tabby" in args.term:
        prepare_tabby()
    if "rio" in args.term:
        prepare_rio()
    mpv_path = None
    if args.mpv_shm_fix:
        from mpv_build import build
        mpv_path = build()
    subprocess.run(
        ["cargo", "build", "--locked", "--release", "--target-dir", ROOT / "target"],
        cwd=ROOT,
        check=True,
    )
    terms = list(dict.fromkeys(args.term))
    cases = list(dict.fromkeys(args.only))
    failed = False
    for i in range(args.repeat):
        order = terms[::-1] if args.reverse_even and i % 2 else terms
        directory = Path(tempfile.mkdtemp(prefix="compare-", dir=CACHE))
        print(directory, flush=True)
        metadata = {
            "round": i + 1,
            "term_order": order,
            "cycles": args.cycles,
            "jobs": args.jobs,
            "virgl_capture": args.virgl,
            "cases": cases,
            "commit": subprocess.check_output(
                ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True
            ).strip(),
            "dirty": bool(subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT)),
            "binary_bytes": (ROOT / "target/release/bcon").stat().st_size,
            "sha256": hashlib.sha256((ROOT / "target/release/bcon").read_bytes()).hexdigest(),
        }
        with ThreadPoolExecutor(args.jobs) as pool:
            results = dict(
                zip(
                    order, pool.map(lambda term, path=directory: evaluate(term, cases, path, args.warm, args.cycles, args.virgl, mpv_path), order)
                )
            )
        for term, r in results.items():
            if args.require_playback:
                for case in cases:
                    if not r.get(case, {}).get("complete", False):
                        failed = True
                        print(term, case, "incomplete playback", flush=True)
            differences = [name for name, status in r["cases"].items() if status == "difference"]
            print(term, "differences", differences, flush=True)
            if "error" in r or (differences and (term == "bcon" or args.strict)):
                failed = True
        (directory / "result.json").write_text(
            json.dumps(dict(metadata, terminals=results), indent=2, ensure_ascii=False) + "\n"
        )
        report(directory, results, cases, args.jobs)
    raise SystemExit(int(failed))


if __name__ == "__main__":
    main()
