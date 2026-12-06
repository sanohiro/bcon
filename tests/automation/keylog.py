#!/usr/bin/env python3
"""Log the raw bytes a terminal application receives, one read per line.

Run inside bcon. Optional modes put the terminal into the state a full-screen
application would use, so a controller can check what bcon forwards:

  --alt     alternate screen (DECSET 1049)
  --kitty   Kitty keyboard protocol, disambiguate flag (CSI > 1 u)
  --mouse   mouse reporting with drag motion, SGR encoding (DECSET 1002 + 1006)

Each read is appended to the log as Python bytes repr. Terminal modes are
restored on exit (SIGTERM, SIGHUP, --stop-on or --timeout); the log then
ends with an EXIT line.
"""

import argparse
import os
import select
import signal
import sys
import termios
import time
import tty


def main():
    p = argparse.ArgumentParser(description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--log", default="/tmp/bcon-keylog.txt")
    p.add_argument("--alt", action="store_true")
    p.add_argument("--kitty", action="store_true")
    p.add_argument("--mouse", action="store_true")
    p.add_argument("--marker", default="", help="text printed before reading, e.g. XYZ")
    p.add_argument("--timeout", type=float, default=300.0)
    p.add_argument("--stop-on", default="", help="exit after receiving this text, e.g. qqq")
    args = p.parse_args()

    fd = sys.stdin.fileno()
    saved = termios.tcgetattr(fd)
    enter, leave = "", ""
    if args.alt:
        enter, leave = enter + "\x1b[?1049h", "\x1b[?1049l" + leave
    if args.kitty:
        enter, leave = enter + "\x1b[>1u", "\x1b[<u" + leave
    if args.mouse:
        enter, leave = enter + "\x1b[?1002h\x1b[?1006h", "\x1b[?1006l\x1b[?1002l" + leave

    stop = False

    def on_signal(signum, frame):
        nonlocal stop
        stop = True

    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGHUP, on_signal)

    with open(args.log, "w", buffering=1) as log:
        try:
            tty.setraw(fd)
            sys.stdout.write(enter + args.marker)
            sys.stdout.flush()
            log.write("READY\n")
            deadline = time.monotonic() + args.timeout
            sentinel, seen = args.stop_on.encode(), b""
            while not stop and time.monotonic() < deadline:
                ready, _, _ = select.select([fd], [], [], 0.2)
                if ready:
                    data = os.read(fd, 4096)
                    if not data:
                        break
                    log.write(repr(data) + "\n")
                    seen = (seen + data)[-64:]
                    if sentinel and sentinel in seen:
                        break
        finally:
            sys.stdout.write(leave)
            sys.stdout.flush()
            termios.tcsetattr(fd, termios.TCSADRAIN, saved)
            log.write("EXIT\n")


if __name__ == "__main__":
    main()
