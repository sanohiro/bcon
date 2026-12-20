#!/usr/bin/python3
"""Shared workload running on the real foreground PTY of each terminal."""

import base64
import errno
import json
import os
import re
import resource
import select
import statistics
import subprocess
import sys
import termios
import time
import traceback
import tty
import wave
from contextlib import contextmanager
from pathlib import Path

from worker import display, run
from playback import clip, HD, RATES, SECONDS, SHARED


@contextmanager
def raw():
    saved = termios.tcgetattr(0)
    try:
        tty.setraw(0)
        yield
    finally:
        termios.tcsetattr(0, termios.TCSANOW, saved)


def cpr():
    display("\033[6n")
    data = b""
    deadline = time.monotonic() + 0.6
    while time.monotonic() < deadline and select.select([0], [], [], 0.5)[0]:
        data += os.read(0, 256)
        match = re.search(rb"\033\[(\d+);(\d+)R", data)
        if match:
            return list(map(int, match.groups()))
    raise TimeoutError("cursor position report")


def query_frames(kind):
    """Exercise serialized terminal replies without changing any cells."""
    cols, rows = os.get_terminal_size()
    requests = [
        ("\033[18t", rb"\x1b\[8;%d;%dt" % (rows, cols)),
        ("\033[?u", rb"\x1b\[\?\d+u"),
        ("\033]11;?\007", rb"\x1b\]11;rgb:[0-9a-f]{4}/[0-9a-f]{4}/[0-9a-f]{4}\x07"),
        ("\033]4;1;?\033\\", rb"\x1b\]4;1;rgb:[0-9a-f]{4}/[0-9a-f]{4}/[0-9a-f]{4}\x1b\\"),
        ("\033[31m\033[0m\033[5n", rb"\x1b\[0n"),
    ]
    if kind == "state":
        # A status reply after each group confirms that the parser reached it.
        requests = [(seq + "\033[5n", rb"\x1b\[0n") for seq in (
            "\033[?25l\r\033[1G\033[1d",  # unchanged cursor
            "\033[?1000;1006;2004h\033[?1000;1006;2004l",  # input modes
            "\033[>1u\033[<u\033(B",  # keyboard and charset
            "\033]8;;https://example.org\007\033]8;;\007",  # empty hyperlink
            "\033]9;4;0\007\033[?2026l",  # already stopped
        )]
    elif kind == "xterm":
        requests = [
            ("\033[1;196}\033[2;25}\033[39;49m\033[5n", rb"\x1b\[0n"),
            ("\033[3;196;255;0;0}\033]4;196;?\007", rb"\x1b\]4;196;rgb:ffff/0000/0000\x07"),
            ("\033]R\033[5n", rb"\x1b\[0n"),
            ('\033["v', rb'\x1b\[%d;%d;1;1;1"w' % (rows, cols)),
            ("\033[1$u", rb"\x1bP0\$s\x1b\\"),
            ("\033[?25n", rb"\x1b\[\?21n"),
            ("\033[?26n", rb"\x1b\[\?27;0;0;5n"),
            ("\033[?62n", rb"\x1b\[0\*\{"),
            ("\033[?63;42n", rb"\x1bP42!~0000\x1b\\"),
            ("\033[?75n", rb"\x1b\[\?70n"),
            ("\033[?85n", rb"\x1b\[\?83n"),
            ("\033]666;vte.progress.hint?;vte.progress.value?\033\\", rb"\x1b\]666\x1b\\"),
            ("\033]133;L\033\\\033]666;vte.progress.hint=1;vte.progress.value=21;vte.progress.\033\\\033[5n", rb"\x1b\[0n"),
            ("\033]776;?\007", rb"\x1b\]776;[1-9]\d*;[1-9]\d*;[1-9]\d*\x07"),
            ("\033[x", rb"\x1b\[2;1;1;128;128;1;0x"),
            ("\033]39;?\007", rb"\x1b\]39;rgb:[0-9a-f]{4}/[0-9a-f]{4}/[0-9a-f]{4}\x07"),
            ("\033]49;?\033\\", rb"\x1b\]49;rgb:[0-9a-f]{4}/[0-9a-f]{4}/[0-9a-f]{4}\x1b\\"),
            ("\033[?1010$p", rb"\x1b\[\?1010;1\$y"),
            ("\033[?4m", rb"\x1b\[>4;[012]m"),
            ("\033P$q>4m\033\\", rb"\x1bP1\$r>4;[012]m\x1b\\"),
            ("\033P$q*|\033\\", rb"\x1bP1\$r%d\*\|\x1b\\" % rows),
            ("\033P$q*x\033\\", rb"\x1bP1\$r[012]\*x\x1b\\"),
            ("\033P$qm\030\033P+q544e\032\033]4;1;?\033[?15n", rb"\x1b\[\?13n"),
            ("\033[1$w", rb"\x1bP1\$u1;1;1;.;.;.;[01];2;L;[B0][B0]AA\x1b\\"),
            ("\033[1;1;2;4#|", rb"\x1b\[0[0-9;:]*m"),
            ("\033[#P\033[#Q\033[?55n", rb"\x1b\[\?53n"),
            ("\033P2$t4/7\033\\\033[2$w\033[?5W", rb"\x1bP2\$u4/7\x1b\\"),
            ("\033[#{\033[0;31m\033P$qm\033\\\033[#}", rb"\x1bP1\$r0;31m\x1b\\"),
        ]
    elif kind == "hidden":
        # Move between replies, including a synchronized update. No scroll.
        requests = [(seq + "\033[5n", rb"\x1b\[0n") for seq in (
            "\033[2;4H", "\r", "\n", "\033M", "\033[?2026h\033[H\033[?2026l",
        )]
    elif kind in ("sync", "transmit", "delete", "missing", "animation", "registry", "erase", "repeat", "crop", "unchanged", "replace"):
        # Reuse an unplaced image and delete a different, absent ID.
        seq = {
            "replace": "\033_Ga=p,i=739,p=1,C=1,w=1,h=1,q=2;\033\\",
            "crop": "\033_Ga=f,i=739,q=2,r=1,x=1,f=24,s=1,v=1;AQID\033\\"
                    "\033_Ga=f,i=739,q=2,r=1,x=1,f=24,s=1,v=1;BAUG\033\\",
            "unchanged": "\033_Ga=f,i=739,q=2,r=1,f=32,s=1,v=1;AAAAAA==\033\\"
                         "\033_Ga=f,i=739,q=2,r=1,f=24,s=1,v=1;AQID\033\\",
            "registry": "",
            "erase": "\033[2K\033[K\033[12X",
            "repeat": "\rstatus: ready\r",
            "sync": "\033[?2026h\033[?2026l",
            "transmit": "\033_Ga=t,i=731,q=2,f=24,s=1,v=1;AQID\033\\",
            "missing": "\033_Ga=p,i=732,q=2;\033\\",
            "animation": "\033_Ga=f,i=731,r=2,q=2,f=24,s=1,v=1;BAUG\033\\"
                         "\033_Ga=c,i=731,r=1,c=2,C=1,q=2;\033\\",
            "delete": "\033_Ga=d,d=I,i=732,q=2;\033\\",
        }[kind]
        requests = [(seq + "\033[5n", rb"\x1b\[0n")] * 5
    with raw():
        display("\033[?25l\033[H")
        try:
            if kind in ("crop", "unchanged", "replace"):
                # Only the first pixel of this two-pixel canvas is displayed.
                display("\033_Ga=T,i=739,p=1,q=2,C=1,f=24,s=2,v=1,w=1,h=1;AQIDBAUG\033\\")
            if kind == "stationary":
                # A gapless root plus one timed frame loops on the same pixels.
                display("\033_Ga=T,i=738,q=2,C=1,f=24,s=1,v=1;AQID\033\\"
                        "\033_Ga=f,i=738,q=2,z=10,f=24,s=1,v=1;BAUG\033\\"
                        "\033_Ga=a,i=738,q=2,s=3,c=2\033\\")
            if kind in ("erase", "repeat"):
                display("\033[2K" + ("status: ready\r" if kind == "repeat" else ""))
            if kind == "registry":
                # Virtual placements occupy the registry without covering text.
                display("".join(f"\033_Ga=T,i={i},U=1,c=1,r=1,q=2,f=24,s=1,v=1;AQID\033\\"
                                for i in range(800, 928)))
            time.sleep(0.15)  # Retire the previous probe and hide the cursor.
            start = time.monotonic_ns() // 1000
            for request, pattern in requests * 20:
                display(request)
                reply = bytearray()
                while not re.fullmatch(pattern, reply):
                    if len(reply) > 100 or not select.select([0], [], [], 1)[0]:
                        raise RuntimeError(f"unexpected reply to {request!r}: {reply!r}")
                    chunk = os.read(0, 128)
                    if not chunk:
                        raise EOFError(f"PTY closed during {request!r}")
                    reply.extend(chunk)
            elapsed = time.monotonic_ns() // 1000 - start
            time.sleep(0.1)  # Include a delayed flip for the final reply.
            return start, time.monotonic_ns() // 1000, elapsed
        finally:
            if kind in ("crop", "unchanged", "replace"):
                display("\033_Ga=d,d=I,i=739,q=2;\033\\")
            if kind == "stationary":
                display("\033_Ga=d,d=I,i=738,q=2;\033\\")
            if kind == "registry":
                display("\033_Ga=d,d=R,x=800,y=927,q=2;\033\\")
            display("\033[?25h")


def probe():
    results = {}
    with raw():
        for string in (
            "A",
            "日本語",
            "ｶﾞ",
            "か\u3099",
            "☰",
            "😀",
            "🇯🇵",
            "❤️",
            "👩‍💻",
            "👍🏽",
            "\U00018e00",
        ):
            display("\033[H\033[2K" + string)
            results[string] = cpr()[1] - 1
        for feature, sequence in (
            ("cursor", "\033[5;4H\033[2B\033[3C"),
            ("save", "\033[3;9H\0337\033[15;1H\0338"),
            ("origin", "\033[5;11r\033[5;2H\033[99B"),
            ("alternate", "\033[r\033[3;6H\033[?1049h\033[H\033[?1049l"),
        ):
            display(sequence)
            results[feature] = cpr()
        display("\033[r")
    return results


MIXED = {
    "ansi": "\033[32mPASS\033[0m  \033[1;34msrc/terminal/grid.rs\033[0m  " + "sample " * 5,
    "cjk": "日本語の表示と入力を確認する。コンソールで開発中です。" + " Rust",
    "emoji": "build ✅  開発 👩‍💻  🇯🇵  ❤️  " + "output " * 4,
}


def drain_listing(directory):
    """Keep ls on a tty but drain its bytes without parsing or drawing."""
    reader, writer = os.openpty()
    try:
        termios.tcsetattr(writer, termios.TCSANOW, termios.tcgetattr(1))
        termios.tcsetwinsize(writer, termios.tcgetwinsize(1))
        data = bytearray()
        start = time.perf_counter()
        with subprocess.Popen(["ls", "-1", "--color=never", directory], stdout=writer,
                              env=dict(os.environ, LC_ALL="C")) as child:
            os.close(writer)
            writer = -1
            while True:
                try:
                    chunk = os.read(reader, 65536)
                except OSError as exc:
                    if exc.errno == errno.EIO:  # Linux PTY slave closed
                        break
                    raise
                if not chunk:
                    break
                data.extend(chunk)
            if child.wait():
                raise RuntimeError("ls PTY drain failed")
        duration = round(1000 * (time.perf_counter() - start), 2)
        if len(data.splitlines()) != 10000:
            raise AssertionError("incomplete ls PTY drain")
        return duration
    finally:
        os.close(reader)
        if writer >= 0:
            os.close(writer)


def write_burst():
    for _ in range(100):
        display(("0123456789" * 7 + "\r\n") * 100)


# Keep the maximum because mpv resets per-file counters during teardown.
MPV_COUNTERS = """
local counts = {}
local function sample(key, value)
    if value then counts[key] = math.max(counts[key] or 0, value) end
end
local keys = {"frame-drop-count", "decoder-frame-drop-count", "vo-delayed-frame-count"}
for _, key in ipairs(keys) do
    mp.observe_property(key, "number", sample)
end
mp.add_periodic_timer(0.05, function()
    local delta = mp.get_property_number("avsync")
    if delta and mp.get_property_number("audio-pts") then
        counts.av_samples = (counts.av_samples or 0) + 1
        sample("max_abs_av_ms", math.abs(delta) * 1000)
    end
end)
mp.add_hook("on_unload", 50, function()
    for _, key in ipairs(keys) do sample(key, mp.get_property_number(key)) end
end)
mp.register_event("shutdown", function()
    local file = assert(io.open("counters.json", "w"))
    file:write(require("mp.utils").format_json(counts))
    file:close()
end)
"""


def kitty_frame(pixel):
    # Pre-encode the payload so the measurement includes PTY transfer and
    # rendering but excludes Python's Base64 cost. Leave room for the marker.
    data = base64.b64encode(pixel * (640 * 360)).decode("ascii")
    chunks = []
    for pos in range(0, len(data), 4096):
        header = "a=T,f=24,s=640,v=360,C=1,q=2," if pos == 0 else ""
        more = int(pos + 4096 < len(data))
        chunks.append(f"\033_G{header}m={more};{data[pos:pos + 4096]}\033\\")
    return "\033[3;1H" + "".join(chunks)


def unmute_hda():
    """Enable the disposable guest's HDA output without installing alsa-utils."""
    import ctypes as c

    alsa = c.CDLL("libasound.so.2")
    mixer = c.c_void_p()
    if alsa.snd_mixer_open(c.byref(mixer), 0) < 0:
        raise RuntimeError("could not open ALSA mixer")
    try:
        if (alsa.snd_mixer_attach(mixer, b"hw:0") < 0 or
                alsa.snd_mixer_selem_register(mixer, None, None) < 0 or
                alsa.snd_mixer_load(mixer) < 0):
            raise RuntimeError("could not load guest HDA mixer")
        alsa.snd_mixer_first_elem.restype = c.c_void_p
        alsa.snd_mixer_elem_next.restype = c.c_void_p
        elem = c.c_void_p(alsa.snd_mixer_first_elem(mixer))
        while elem:
            if alsa.snd_mixer_selem_has_playback_switch(elem):
                alsa.snd_mixer_selem_set_playback_switch_all(elem, 1)
            if alsa.snd_mixer_selem_has_playback_volume(elem):
                low, high = c.c_long(), c.c_long()
                alsa.snd_mixer_selem_get_playback_volume_range(elem, c.byref(low), c.byref(high))
                alsa.snd_mixer_selem_set_playback_volume_all(elem, high)
            elem = c.c_void_p(alsa.snd_mixer_elem_next(elem))
    finally:
        alsa.snd_mixer_close(mixer)


def workload(name):
    if name == "vt-audit":
        import vt_audit
        with raw():
            return vt_audit.worker()
    display("\033[0m\033[2J\033[H")
    if name == "touchpad":
        # Record completed SGR wheel reports in the same clock as uinput.
        with raw():
            display("\033[?1000h\033[?1006h")
            events = []
            partial = b""
            try:
                Path("touchpad.ready").touch()
                while select.select([0], [], [], 30)[0]:
                    partial += os.read(0, 4096)
                    now = time.monotonic_ns()
                    while b"M" in partial:
                        report, partial = partial.split(b"M", 1)
                        match = re.fullmatch(rb"\x1b\[<(64|65);\d+;\d+", report)
                        if not match:
                            raise ValueError(report)
                        events.append((now, int(match[1])))
                    if partial == b"\r":
                        return events
                raise TimeoutError("touchpad stream")
            finally:
                display("\033[?1006l\033[?1000l")
    if name in RATES:
        clip(Path("motion.y4m"), RATES[name], *HD.get(name, (640, 360)))
        player = "./mpv-test" if Path("mpv-test").is_file() else "mpv"
        args = [player, "--no-config", "--no-audio", "--vo=kitty", "--osd-level=0", "--really-quiet"]
        if name in HD:
            w, h = HD[name]
            args.extend([f"--vo-kitty-width={w}", f"--vo-kitty-height={h}"])
        if name in ("av60", "hda60"):
            # Virtual HDA carries four clicks aligned with numbered frames.
            with wave.open("clock.wav", "wb") as audio:
                audio.setparams((2, 2, 48000, 0, "NONE", ""))
                pcm = bytearray(4 * 48000 * (SECONDS + 1))
                if name == "hda60":
                    for i in range(SECONDS):
                        offset = 4 * (24000 + i * 48000)
                        pcm[offset:offset + 1920] = b"\x00\x40" * 960
                audio.writeframes(pcm)
            args.remove("--no-audio")
            args.append("--audio-file=clock.wav")
            if name == "hda60":
                unmute_hda()
                args.extend(["--ao=alsa", "--audio-device=alsa/hw:0,0"])
            else:
                args.append("--ao=null")
        if name in ("small60", "hda60"):
            args.extend(["--vo-kitty-width=640", "--vo-kitty-height=360"])
        if name in SHARED:
            args.append("--vo-kitty-use-shm=yes")
        counters = Path("counters.json")
        counters.unlink(missing_ok=True)
        Path("counters.lua").write_text(MPV_COUNTERS)
        args.append("--script=./counters.lua")
        log = Path("bcon.log")
        offset = log.stat().st_size
        Path(f"{name}.ready").touch()
        time.sleep(0.35)
        start = time.monotonic()
        saved = termios.tcgetattr(1)
        stats = {"opost_before": bool(saved[1] & termios.OPOST)}
        try:
            if name == "opostoff60":
                mode = saved.copy()
                mode[1] &= ~termios.OPOST
                termios.tcsetattr(1, termios.TCSANOW, mode)
            proc = subprocess.run(args + ["motion.y4m"], timeout=30)
        finally:
            if name == "opostoff60":
                termios.tcsetattr(1, termios.TCSANOW, saved)
        stats.update(status=proc.returncode, runtime_s=round(time.monotonic() - start, 3))
        if counters.exists():
            stats["mpv"] = json.loads(counters.read_text()) or {}
        if Path("comparison").read_text().strip() != "bcon":
            return stats
        with log.open("rb") as stream:
            stream.seek(offset)
            stages = {}
            stats["kitty_decodes"] = 0
            stats["kitty_errors"] = 0
            stats["shm_open_errors"] = 0
            for line in stream:
                stats["kitty_decodes"] += int(b"Kitty image decode complete:" in line)
                stats["kitty_errors"] += int(b"Kitty decode error:" in line)
                stats["shm_open_errors"] += int(b"shm_open failed:" in line)
                if b"video timing us:" in line:
                    for key, value in re.findall(rb"(\w+)=(\d+)", line):
                        if key == b"preupload" and int(value) == 0:
                            continue
                        stages.setdefault(key.decode(), []).append(int(value))
            if stages:
                stats["stages_us"] = {
                    key: {"count": len(values), "median": statistics.median(values),
                          "p95": sorted(values)[(95 * len(values) - 1) // 100]}
                    for key, values in stages.items()
                }
        return stats
    if name == "alphabet":
        alphabet = "".join(map(chr, range(33, 127)))
        display(f"{alphabet}\r\n\033[1m{alphabet}\033[0m\r\n日本語にほんご\r\n")
        Path("alphabet.ready").touch()
        input()
        return
    if name == "keys":
        with raw():
            display("\033[?1000h\033[?1006h")
            try:
                timed = Path("frame-timing").exists()
                if timed:
                    display("\033[?12h\033[?25l")
                Path("keys.ready").touch()
                if timed:
                    # The first key resets blink phase. No PTY echo or
                    # visible cursor can justify a frame for the second.
                    for key in (b"j", b"k"):
                        if not select.select([0], [], [], 4)[0] or os.read(0, 1) != key:
                            raise RuntimeError("missing hidden cursor key")
                        time.sleep(.15)
                        if key == b"j":
                            start = time.monotonic_ns() // 1000
                    end = time.monotonic_ns() // 1000
                    display("\033[?12l\033[?25h")
                buf = bytearray()
                while not buf.endswith(b"\r") and select.select([0], [], [], 4)[0]:
                    buf.extend(os.read(0, 256))
                data = buf.removesuffix(b"\r").decode()
                return [data, start, end] if timed else data
            finally:
                display("\033[?1006l\033[?1000l")
    if name == "probe":
        result = probe()
        if Path("frame-timing").exists():
            for kind in ("query", "state", "xterm", "hidden", "stationary", "sync", "transmit", "delete", "missing", "animation", "registry", "erase", "repeat", "crop", "unchanged", "replace"):
                result[kind + "_frames"] = query_frames(kind)
        return result
    if name == "idle":
        pid = int(Path("terminal.pid").read_text())

        def ticks():
            fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
            return int(fields[11]) + int(fields[12])

        time.sleep(0.5)
        start = time.monotonic()
        before = ticks()
        time.sleep(3)
        return round(
            100 * (ticks() - before) / os.sysconf("SC_CLK_TCK") / (time.monotonic() - start), 2
        )
    if name in ("burst", "cjkburst", "emojiburst", "regionburst"):
        # The marker is the final write, with no intervening cursor query.
        with raw():
            if name == "regionburst":
                display("\033[2;r\033[1;26HHEADER")
            Path(f"{name}.ready").touch()
            for i in range(11):
                if os.read(0, 1) != b"x":
                    raise ValueError("unexpected burst input")
                if name == "regionburst":
                    display("\033[999;1H")
                if name in ("burst", "regionburst"):
                    write_burst()
                else:
                    batch = (MIXED[name.removesuffix("burst")] + "\r\n") * 100
                    for _ in range(100):
                        display(batch)
                color = "17;153;221" if i % 2 == 0 else "237;91;63"
                display(f"\033[H\033[48;2;{color}m" + " " * 22 + "\033[0m")
            os.read(0, 1)
            if name == "regionburst":
                display("\033[r")
        return
    if name in ("listing", "syncls", "buffered", "bdir"):
        directory = Path("files")
        directory.mkdir(exist_ok=True)
        for i in range(10000):
            (directory / f"{i:05d}-source-file.rs").touch()
        durations = []
        usage = []
        saved = termios.tcgetattr(0)
        try:
            tty.setcbreak(0)  # Keep shell output processing enabled.
            if name == "syncls":
                drain = [drain_listing(directory) for _ in range(11)]
            cmd = {"listing": ["ls"], "syncls": ["ls"], "buffered": ["stdbuf", "-o64K", "ls"], "bdir": ["./bdir"]}[name]
            Path(f"{name}.ready").write_text(str(os.get_terminal_size().lines))
            for i in range(11):
                if os.read(0, 1) != b"x":
                    raise ValueError("unexpected listing input")
                if name == "syncls":
                    display("\033[?2026h")
                try:
                    before = resource.getrusage(resource.RUSAGE_CHILDREN)
                    start = time.perf_counter()
                    subprocess.run([*cmd, "-1", "--color=never", directory], check=True,
                                   env=dict(os.environ, LC_ALL="C"))
                    durations.append(round(1000 * (time.perf_counter() - start), 2))
                finally:
                    if name == "syncls":
                        display("\033[?2026l")
                color = "17;153;221" if i % 2 == 0 else "237;91;63"
                display(f"10000  \033[48;2;{color}m" + " " * 22 + "\033[0m")
                after = resource.getrusage(resource.RUSAGE_CHILDREN)
                usage.append({
                    "start_s": start,
                    "user_ms": round((after.ru_utime - before.ru_utime) * 1000, 3),
                    "system_ms": round((after.ru_stime - before.ru_stime) * 1000, 3),
                    "voluntary": after.ru_nvcsw - before.ru_nvcsw,
                    "involuntary": after.ru_nivcsw - before.ru_nivcsw,
                })
                os.read(0, 1)
                display("\033[2J\033[H")
        finally:
            termios.tcsetattr(0, termios.TCSANOW, saved)
        result = {"durations": durations, "usage": usage}
        if name == "syncls":
            result["drain"] = drain
        return result
    if name == "mixed":
        values = {}
        with raw():
            for kind, line in MIXED.items():
                batch = (line + "\r\n") * 100
                samples = []
                for _ in range(5):
                    start = time.perf_counter()
                    for _ in range(100):
                        display(batch)
                    cpr()
                    samples.append(round(1000 * (time.perf_counter() - start), 2))
                values[kind] = samples
        return values
    if name == "flood":
        # Measure parsing plus PTY writes. The CPR barrier does not imply scanout.
        with raw():
            samples = []
            for _ in range(3):
                start = time.perf_counter()
                write_burst()
                cpr()
                samples.append(round(1000 * (time.perf_counter() - start), 2))
            return samples
    if name == "scroll":
        # 120 paced screen updates. Mark the newest update at the top left.
        with raw():
            display("\033[999;1H")
            Path("scroll.ready").touch()
            os.read(0, 1)
            start = time.monotonic()
            writes = []
            for index in range(1, 121):
                time.sleep(max(0, start + index / 60 - time.monotonic()))
                writes.append(time.monotonic_ns() // 1000)
                lines = (f"{index:03d} " + "terminal scroll " * 4 + "\r\n") * 4
                display(lines + f"\0337\033[H\033[48;2;{index + 50};96;201m          \033[0m\0338")
            os.read(0, 1)
            end = time.monotonic_ns() // 1000
            if Path("comparison").read_text().strip() == "bcon":
                # The host must see the clear before checking the reference frame.
                display("\033[2J\033[H")
                os.read(0, 1)
                rows = os.get_terminal_size().lines
                # Four rows per update, followed by an empty cursor row.
                body = "".join(
                    f"{120 - offset // 4:03d} " + "terminal scroll " * 4 + "\r\n"
                    for offset in reversed(range(rows - 1))
                )
                display(body + "\0337\033[H\033[48;2;170;96;201m          \033[0m\0338")
                os.read(0, 1)
            return [writes[0], end]
    if name in ("latency", "typing", "click", "preview", "kittyload"):
        images = name in ("preview", "kittyload")
        hz = {"preview": 30, "kittyload": 60}.get(name, 120)
        if name == "kittyload":
            frames = [kitty_frame(bytes(pixel)) for pixel in ((255, 0, 0), (0, 0, 255))]
        with raw():
            if name == "click":
                display("\033[?1000h\033[?1006h")
            if name in ("typing", "click"):
                display(f"\033[2;{os.get_terminal_size().lines}r\033[999;1H")
            Path(f"{name}.ready").touch()
            next_tick = start = time.monotonic()
            batches = 0

            def wait_input():
                nonlocal next_tick, batches
                if name == "latency":
                    return
                # Keep scrolling even between mouse press and release.
                while True:
                    now = time.monotonic()
                    if now >= next_tick:
                        if name == "kittyload":
                            display(frames[batches % 2])
                        elif name == "preview":
                            rgb = "100;0;0" if batches % 2 else "0;0;100"
                            bands = "-".join(["!640~"] * 60)
                            display(f'\033[3;1H\033Pq"1;1;640;360#1;2;{rgb}#1{bands}\033\\')
                        else:
                            display((f"{batches:08d} " + "output " * 9 + "\r\n") * 32)
                        batches += 1
                        next_tick = max(now, next_tick) + 1 / hz
                    if select.select([0], [], [], max(0, next_tick - time.monotonic()))[0]:
                        return

            try:
                for i in range(100):
                    wait_input()
                    if name == "click":
                        event = bytearray()
                        while len(event) < 64 and not event.endswith(b"M"):
                            event.extend(os.read(0, 1))
                        if not re.fullmatch(rb"\x1b\[<0;\d+;\d+M", event):
                            raise ValueError(f"unexpected mouse event {event!r}")
                    elif os.read(0, 1) != b"x":
                        raise ValueError("unexpected latency input")
                    color = "17;153;221" if i % 2 == 0 else "237;91;63"
                    display(f"\0337\033[H\033[48;2;{color}m" + " " * 22 + "\033[0m\0338")
                    if name == "click":
                        wait_input()
                        release = bytearray()
                        while len(release) < 32 and not release.endswith(b"m"):
                            release.extend(os.read(0, 1))
                        if release != event[:-1] + b"m":
                            raise ValueError(f"unexpected mouse release {release!r}")
                rate = round(batches * (1 if images else 32) / (time.monotonic() - start))
                os.read(0, 1)
                return rate
            finally:
                display("\033[?1006l\033[?1000l\033[r")
    if name == "ime":
        display("Mozc > ")
        Path("ime.ready").touch()
        return sys.stdin.buffer.readline().decode().strip()
    if name == "style":
        display(
            "ASCII abc XYZ 0123456789 | 日本語 ｶﾞ が 😀 🇯🇵 ❤️ 👩‍💻\r\n"
            "┌────────┬────────┐\r\n│ █▀▄▌▐  │ ⣿⠿⠶⣀   │\r\n└────────┴────────┘\r\n"
            "\033[1mBold\033[m  \033[3mItalic\033[m  \033[4mUnderline\033[m  \033[9mStrike\033[m     \r\n"
        )
        for x in range(80):
            display(f"\033[48;2;{x * 3};{255 - x * 3};128m ")
        display("\033[0m\r\n")
        Path("style.ready").touch()
        input()
        return
    return run(name)


os.chdir(Path.home())
if Path("warm").exists():
    display("warmup")
    time.sleep(0.5)
    sys.exit(0)
os.environ["SHELL"] = "/bin/bash"
startup_ms = (time.monotonic_ns() - int(Path("launch.ns").read_text())) / 1_000_000
Path("info.json").write_text(
    json.dumps({"term": os.getenv("TERM"), "startup_ms": round(startup_ms, 2)})
)
ready = "\033[0m\033[2J\033[H\033[48;2;53;184;104m" + " " * 16 + "\033[0m comparison ready"
if Path("startup-echo").exists():
    # Accept input as soon as the first marker becomes visible.
    with raw():
        display(ready)
        if os.read(0, 1) != b"x":
            raise RuntimeError("unexpected startup key")
        display("\033[H\033[48;2;201;96;51m" + " " * 16 + "\033[0m x")
        time.sleep(30)  # The startup runner normally terminates this session.
    sys.exit(0)

while True:
    display(ready)
    while not Path("request").exists():
        time.sleep(0.05)
    name = Path("request").read_text().strip()
    Path("request").unlink()
    try:
        data = {"grid": tuple(os.get_terminal_size()), "value": workload(name)}
    except Exception:  # noqa: BLE001 - send the exact guest traceback to the host
        data = {"error": traceback.format_exc()}
    Path("tmp-result").write_text(json.dumps(data))
    Path("tmp-result").replace(name + ".done")
