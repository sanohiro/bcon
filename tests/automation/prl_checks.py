#!/usr/bin/env python3
"""Keyboard checks for bcon in a Parallels VM, driven from the macOS host.

Keys go through `prlctl send-key-event` (the VM's virtual keyboard, the same
path as real typing) and keylog.py writes into the shared project folder, so
this host reads what the application received without SSH or the input
helper. Screens are captured with `prlctl capture`.

Requirements: the VM mounts this checkout (default ~/prj/bcon in the guest),
and bcon on the VM's active VT shows an idle shell prompt in $HOME.

  prl_checks.py                    default cases
  prl_checks.py --swap             with xkb_options = "ctrl:swap_lalt_lctl"
  prl_checks.py --only NAME ...    run selected cases (see --list)
"""

import argparse
import ast
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WORK = ROOT / "work" / "prl"          # /work/ is gitignored
LOG = WORK / "log.txt"
SHOTS = WORK / "shots"

# PC set-1 scan codes; extended keys carry the 0xE0 prefix in the high byte.
SC = {
    "ESC": 1, "MINUS": 12, "EQUAL": 13, "BACKSPACE": 14, "TAB": 15,
    "LEFTBRACE": 26, "RIGHTBRACE": 27, "ENTER": 28, "CTRL": 29,
    "SEMICOLON": 39, "APOSTROPHE": 40, "GRAVE": 41, "SHIFT": 42,
    "BACKSLASH": 43, "COMMA": 51, "DOT": 52, "SLASH": 53, "ALT": 56,
    "SPACE": 57, "CAPSLOCK": 58, "NUMLOCK": 69, "KP7": 71, "KP8": 72,
    "KP9": 73, "KP4": 75, "KP5": 76, "KP6": 77, "KP1": 79, "KP2": 80,
    "KP3": 81, "KP0": 82,
    "HOME": 0xE047, "UP": 0xE048, "LEFT": 0xE04B, "RIGHT": 0xE04D,
    "END": 0xE04F, "DOWN": 0xE050, "RCTRL": 0xE01D, "RALT": 0xE038,
}
for i, row in enumerate(("QWERTYUIOP", "ASDFGHJKL", "ZXCVBNM")):
    SC.update({c: (16, 30, 44)[i] + j for j, c in enumerate(row)})
SC.update({str((i + 1) % 10): 2 + i for i in range(10)})
SC.update({f"F{i}": 58 + i for i in range(1, 11)})

# US layout: character -> (key, shifted)
CHARS = {c.lower(): (c, False) for c in "ABCDEFGHIJKLMNOPQRSTUVWXYZ"}
CHARS.update({c: (c, True) for c in "ABCDEFGHIJKLMNOPQRSTUVWXYZ"})
CHARS.update({str(i): (str(i), False) for i in range(10)})
for plain, shifted, key in [("-", "_", "MINUS"), ("=", "+", "EQUAL"),
                            ("[", "{", "LEFTBRACE"), ("]", "}", "RIGHTBRACE"),
                            (";", ":", "SEMICOLON"), ("'", '"', "APOSTROPHE"),
                            ("`", "~", "GRAVE"), ("\\", "|", "BACKSLASH"),
                            (",", "<", "COMMA"), (".", ">", "DOT"),
                            ("/", "?", "SLASH"), (" ", None, "SPACE")]:
    CHARS[plain] = (key, False)
    if shifted:
        CHARS[shifted] = (key, True)
CHARS.update({s: (str(i), True) for i, s in zip("1234567890", "!@#$%^&*()")})


class VM:
    def __init__(self, name, guest_root):
        self.name, self.guest_root = name, guest_root

    def key(self, name, event=None):
        code = SC[name.upper()]
        # Parallels sometimes drops a key release, and bcon then repeats the
        # key until the next release arrives. Every release is sent twice; a
        # release for a key that is not down is ignored by libinput.
        events = [event] if event else ["press", "release"]
        if events[-1] == "release":
            events.append("release")
        for ev in events:
            subprocess.run(["prlctl", "send-key-event", self.name, "--scancode",
                            str(code), "--event", ev], check=True, capture_output=True)

    def chord(self, chord):
        *mods, last = chord.split("+")
        for m in mods:
            self.key(m, "press")
        self.key(last)
        for m in reversed(mods):
            self.key(m, "release")
        time.sleep(0.05)

    def tap(self, *chords):
        for c in chords:
            self.chord(c)

    def type(self, text):
        for ch in text:
            key, shifted = CHARS[ch]
            self.chord(f"SHIFT+{key}" if shifted else key)

    def capture(self, name):
        SHOTS.mkdir(parents=True, exist_ok=True)
        path = SHOTS / f"{name}.png"
        subprocess.run(["prlctl", "capture", self.name, "--file", str(path)],
                       check=True, capture_output=True)
        return path


def read_log():
    try:
        lines = LOG.read_text().splitlines()
    except FileNotFoundError:
        return None
    if not lines or lines[0] != "READY":
        return None
    return b"".join(ast.literal_eval(line) for line in lines[1:] if line != "EXIT")


def wait_for(pred, timeout=8.0):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if (v := pred()) is not None:
            return v
        time.sleep(0.1)
    return None


class Runner:
    def __init__(self, vm):
        self.vm, self.failed, self.results = vm, 0, []

    def start(self, opts=""):
        # Parallels occasionally drops a key press as well, so a mistyped
        # launcher line is cleared and typed again.
        launcher = f"{self.vm.guest_root}/work/prl/k"
        for _ in range(3):
            LOG.unlink(missing_ok=True)
            self.vm.tap("CTRL+U")
            self.vm.type(f"sh {launcher} {opts}".rstrip())
            self.vm.tap("ENTER")
            if wait_for(read_log, 5) is not None:
                return
        raise RuntimeError("keylog.py did not start (is a shell prompt in focus?)")

    def stop(self):
        """Stop keylog from the keyboard: the launcher passes --stop-on qqq."""
        time.sleep(0.4)
        data = read_log()
        for _ in range(3):
            self.vm.type("qqq")
            if wait_for(lambda: True if not keylog_running() else None, 4):
                break
        else:
            raise RuntimeError("keylog.py did not stop on qqq")
        time.sleep(0.3)
        return data

    def check(self, name, ok, got, want):
        self.results.append((name, ok))
        print(f"{'PASS' if ok else 'FAIL'}  {name}", flush=True)
        if not ok:
            self.failed += 1
            print(f"      want {want!r}\n      got  {got!r}", flush=True)

    def case(self, name, opts, keys, want=None, contains=None, excludes=()):
        # One retry, since Parallels can drop an injected key; reported.
        for attempt in (1, 2):
            ok, got, expect = self.attempt(opts, keys, want, contains, excludes)
            if ok:
                break
            if attempt == 1:
                print(f"RETRY {name}  (got {got!r})", flush=True)
        self.check(name, ok, got, expect)

    def attempt(self, opts, keys, want, contains, excludes):
        self.start(opts)
        if callable(keys):
            keys()
        else:
            self.vm.tap(*keys)
        got = self.stop()
        if want is not None:
            return got == want, got, want
        ok = got is not None and contains in got and not any(x in got for x in excludes)
        return ok, got, f"contains {contains!r}, none of {list(excludes)!r}"


def keylog_running():
    try:
        return LOG.read_text().splitlines()[-1] != "EXIT"
    except (FileNotFoundError, IndexError):
        return False


NAV = [("SHIFT+LEFT", b"\x1b[1;2D"), ("SHIFT+RIGHT", b"\x1b[1;2C"),
       ("SHIFT+UP", b"\x1b[1;2A"), ("SHIFT+DOWN", b"\x1b[1;2B"),
       ("SHIFT+HOME", b"\x1b[1;2H"), ("SHIFT+END", b"\x1b[1;2F")]


def default_cases(r, copy, paste):
    vm = r.vm
    burst = "the quick brown fox jumps over the lazy dog " * 6
    return {
        # Sanity check for the key path itself: a lost release shows up as
        # repeated characters (bcon keeps repeating a key it thinks is held).
        "burst": lambda: r.case(
            "burst: typed text arrives exactly", "",
            lambda: vm.type(burst), want=burst.encode()),
        "primary-select": lambda: r.case(
            f"primary: Shift+Left selects, {copy} / {paste}", "--marker XYZ",
            ["SHIFT+LEFT"] * 3 + [copy, paste], contains=b"XYZ", excludes=[b"\x1b"]),
        "primary-alt-shift": lambda: r.case(
            "primary: Alt+Shift+Left reaches app", "", ["ALT+SHIFT+LEFT"],
            want=b"\x1b[1;4D"),
        "alt-nav": lambda: r.case(
            "--alt: Shift+nav reaches app", "--alt", [k for k, _ in NAV],
            want=b"".join(b for _, b in NAV)),
        "alt-kitty-nav": lambda: r.case(
            "--alt --kitty: Shift+nav reaches app", "--alt --kitty",
            [k for k, _ in NAV], want=b"".join(b for _, b in NAV)),
        "kitty-ctrl": lambda: r.case(
            "kitty: Ctrl+A, Ctrl+]", "--kitty", ["CTRL+A", "CTRL+RIGHTBRACE"],
            want=b"\x1b[97;5u\x1b[93;5u"),
        "kitty-kp": lambda: r.case(
            "kitty: Alt+KP1 with NumLock on", "--kitty",
            ["NUMLOCK", "ALT+KP1", "NUMLOCK"], want=b"\x1b[49;3u"),
        # Hold A with Ctrl, release Ctrl mid-repeat: repeats must turn into 'a'.
        "repeat-release-mod": lambda: r.case(
            "repeat: releasing Ctrl mid-hold stops Ctrl+A", "",
            lambda: (vm.key("CTRL", "press"), vm.key("A", "press"),
                     time.sleep(1.0), vm.key("CTRL", "release"),
                     time.sleep(0.6), vm.key("A", "release")),
            contains=b"\x01a", excludes=[b"a\x01"]),
        # NumLock (a locked modifier) must survive switching VTs away and
        # back. NumLock rather than CapsLock: Parallels resyncs CapsLock.
        "locks-vt": lambda: lock_case(r),
        "right-ctrl": lambda: r.case(
            "right Ctrl+C is Ctrl+C", "", ["RCTRL+C"], want=b"\x03"),
    }


def lock_case(r):
    vm = r.vm
    r.start("--kitty")
    vm.tap("NUMLOCK")
    time.sleep(0.5)
    vm.tap("CTRL+ALT+F3")
    time.sleep(2)
    vm.capture("locks-vt3")
    vm.tap("CTRL+ALT+F2")
    time.sleep(2)
    vm.tap("ALT+KP1")
    got = r.stop()
    want = b"\x1b[49;3u"
    if got == want:
        vm.tap("NUMLOCK")
    else:
        print("      NumLock state unknown; restart bcon to reset it")
    r.check("locks: NumLock survives a VT switch", got == want, got, want)


def swap_cases(r, copy, paste):
    return {
        "swap-alt-is-ctrl": lambda: r.case(
            "swap: physical Alt+C is Ctrl+C", "", ["ALT+C"], want=b"\x03"),
        "swap-ctrl-is-alt": lambda: r.case(
            "swap: physical Ctrl+C is Alt+C", "", ["CTRL+C"], want=b"\x1bc"),
    }


def main():
    p = argparse.ArgumentParser(description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--vm", default="Ubuntu Linux Server")
    p.add_argument("--guest-root", default="~/prj/bcon",
                   help="this checkout's path inside the guest")
    p.add_argument("--copy", default="CTRL+SHIFT+C")
    p.add_argument("--paste", default="CTRL+SHIFT+V")
    p.add_argument("--swap", action="store_true")
    p.add_argument("--only", nargs="*")
    p.add_argument("--list", action="store_true")
    args = p.parse_args()

    WORK.mkdir(parents=True, exist_ok=True)
    # Short launcher typed in the guest shell; paths resolve inside the guest.
    (WORK / "k").write_text(
        '#!/bin/sh\nd=$(dirname "$0")\nrm -f "$d/log.txt"\n'
        'exec python3 "$d/../../tests/automation/keylog.py" --log "$d/log.txt"'
        ' --stop-on qqq "$@"\n')
    r = Runner(VM(args.vm, args.guest_root))
    cases = (swap_cases if args.swap else default_cases)(r, args.copy.upper(),
                                                         args.paste.upper())
    if args.list:
        print("\n".join(cases))
        return 0
    for name in args.only or cases:
        cases[name]()
    # A key bcon still thinks is held keeps changing the screen.
    a, b = r.vm.capture("after-1").read_bytes(), (time.sleep(1.5), r.vm.capture("after"))[1]
    if a != b.read_bytes():
        print("WARNING  screen still changing: a key may be stuck; releasing all keys")
        for name in SC:
            r.vm.key(name, "release")
    shot = b
    print(f"\n{r.failed} failed   (screen: {shot})")
    return 1 if r.failed else 0


if __name__ == "__main__":
    sys.exit(main())
