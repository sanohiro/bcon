#!/usr/bin/env python3
"""Keyboard forwarding checks for a live bcon session (PR #30 changes).

Requires the input helper to be running (see README.md) and the bcon session
on the target VT to show an idle shell prompt of the test user. Each case
starts keylog.py in that shell by typing, sends keys through the helper, stops
keylog.py and compares the bytes it received.

  keyboard_checks.py              default cases (default xkb options)
  keyboard_checks.py --swap       run only with xkb_options = "ctrl:swap_lalt_lctl"
  keyboard_checks.py --locks      CapsLock across a VT switch (runs sudo chvt;
                                  asks you to restart the helper midway)
"""

import argparse
import ast
import os
import subprocess
import sys
import time
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
HELPER = HERE / "input_helper.py"
KEYLOG = HERE / "keylog.py"
LOG = "/tmp/bcon-keylog.txt"


def helper(*args):
    r = subprocess.run([sys.executable, "-I", "-B", str(HELPER), *args],
                       capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"helper {args}: {r.stdout.strip()} {r.stderr.strip()}")


def tap(*chords, delay=0.08):
    for c in chords:
        helper("tap", c)
        time.sleep(delay)


def wait_for(pred, timeout=5.0):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if pred():
            return True
        time.sleep(0.05)
    return False


def read_log():
    try:
        lines = Path(LOG).read_text().splitlines()
    except FileNotFoundError:
        return None
    if not lines or lines[0] != "READY":
        return None
    return b"".join(ast.literal_eval(line) for line in lines[1:] if line != "EXIT")


def start_keylog(opts):
    Path(LOG).unlink(missing_ok=True)
    helper("text", f"python3 {KEYLOG} --log {LOG} {opts}".rstrip())
    tap("ENTER")
    if not wait_for(lambda: read_log() is not None):
        raise RuntimeError("keylog.py did not start (is a shell prompt in focus?)")


def stop_keylog():
    time.sleep(0.4)
    data = read_log()
    subprocess.run(["pkill", "-TERM", "-f", f"keylog.py --log {LOG}"], check=False)
    time.sleep(0.5)
    return data


class Result:
    def __init__(self):
        self.failed = 0

    def check(self, name, ok, got, want):
        print(f"{'PASS' if ok else 'FAIL'}  {name}")
        if not ok:
            self.failed += 1
            print(f"      want {want!r}\n      got  {got!r}")


def case(res, name, opts, keys, want=None, contains=None, excludes=None):
    start_keylog(opts)
    tap(*keys)
    got = stop_keylog()
    if want is not None:
        res.check(name, got == want, got, want)
    else:
        ok = got is not None and contains in got and not any(x in got for x in excludes or [])
        res.check(name, ok, got, f"contains {contains!r}, none of {excludes!r}")


def keybind(action, default):
    """First binding for an action from bcon's layered config, as a helper chord."""
    value = default
    paths = [Path("/etc/bcon/config.toml"), Path.home() / ".config/bcon/config.toml"]
    if os.environ.get("BCON_CONFIG"):
        paths = [Path(os.environ["BCON_CONFIG"])]
    for path in paths:
        try:
            keybinds = tomllib.loads(path.read_text()).get("keybinds", {})
        except FileNotFoundError:
            continue
        if action in keybinds:
            v = keybinds[action]
            value = v if isinstance(v, str) else v[0]
    return value.upper()


def default_cases(res):
    copy, paste = keybind("copy", "ctrl+shift+c"), keybind("paste", "ctrl+shift+v")
    # Primary screen: Shift+Left selects in bcon (nothing reaches the app);
    # copy + paste delivers the selected marker text.
    case(res, f"primary: Shift+Left selects, {copy} / {paste}", "--marker XYZ",
         ["SHIFT+LEFT"] * 3 + [copy, paste],
         contains=b"XYZ", excludes=[b"\x1b"])
    case(res, "primary: Alt+Shift+Left reaches app", "",
         ["ALT+SHIFT+LEFT"], want=b"\x1b[1;4D")

    nav = [("SHIFT+LEFT", b"\x1b[1;2D"), ("SHIFT+RIGHT", b"\x1b[1;2C"),
           ("SHIFT+UP", b"\x1b[1;2A"), ("SHIFT+DOWN", b"\x1b[1;2B"),
           ("SHIFT+HOME", b"\x1b[1;2H"), ("SHIFT+END", b"\x1b[1;2F")]
    for opts in ("--alt", "--alt --kitty"):
        case(res, f"{opts}: Shift+nav reaches app", opts,
             [k for k, _ in nav], want=b"".join(b for _, b in nav))

    case(res, "kitty: Ctrl+A, Ctrl+]", "--kitty",
         ["CTRL+A", "CTRL+RIGHTBRACE"], want=b"\x1b[97;5u\x1b[93;5u")
    # bcon starts with NumLock off; toggle on, test, toggle back.
    case(res, "kitty: Alt+KP1 with NumLock on", "--kitty",
         ["NUMLOCK", "ALT+KP1", "NUMLOCK"], want=b"\x1b[49;3u")


def swap_cases(res):
    # Physical Left Alt is Ctrl, physical Left Ctrl is Alt.
    case(res, "swap: physical Alt+C is Ctrl+C", "", ["ALT+C"], want=b"\x03")
    case(res, "swap: physical Ctrl+C is Alt+C", "", ["CTRL+C"], want=b"\x1bc")


def lock_cases(res):
    start_keylog("")
    tap("CAPSLOCK")
    try:
        for vt in ("3", "2"):
            subprocess.run(["sudo", "chvt", vt], check=True)
            time.sleep(1.0)
        # The helper refuses all input once the foreground VT has changed.
        input("VT switched back. Restart the input helper (Ctrl+C, then start it"
              " again), then press Enter here: ")
        helper("status")
        tap("A")
        got = stop_keylog()
    finally:
        subprocess.run(["pkill", "-TERM", "-f", f"keylog.py --log {LOG}"], check=False)
    res.check("locks: CapsLock survives VT switch", got == b"A", got, b"A")
    if got == b"A":
        tap("CAPSLOCK")
    else:
        print("CapsLock state in bcon is unknown now; restart bcon to clear it:"
              " sudo systemctl restart bcon@tty2")


def main():
    p = argparse.ArgumentParser(description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    g = p.add_mutually_exclusive_group()
    g.add_argument("--swap", action="store_true")
    g.add_argument("--locks", action="store_true")
    args = p.parse_args()

    # The keys typed by the helper must reach bcon's shell, not this script.
    if os.environ.get("TERM_PROGRAM") == "bcon":
        sys.exit("Run this from an SSH session, not inside the bcon under test.")
    helper("status")
    res = Result()
    (swap_cases if args.swap else lock_cases if args.locks else default_cases)(res)
    print(f"\n{res.failed} failed")
    return 1 if res.failed else 0


if __name__ == "__main__":
    sys.exit(main())
