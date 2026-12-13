#!/usr/bin/env python3
"""Run in a logged-in bcon pane with security.allow_kitty_remote enabled."""
import base64
import os
from pathlib import Path
import select
import sys
import tempfile
import termios
import time
import tty


def transmit(path, *, width=1):
    name = base64.b64encode(os.fsencode(path.name)).decode()
    request = f"\033_Ga=t,t=s,f=24,s={width},v=1,i=1073741823;{name}\033\\"
    sys.stdout.write(request)
    sys.stdout.flush()
    fd = sys.stdin.fileno()
    end = time.monotonic() + 3
    reply = bytearray()
    while not reply.endswith(b"\033\\"):
        remaining = end - time.monotonic()
        if remaining <= 0 or not select.select([fd], [], [], remaining)[0]:
            raise TimeoutError(f"no Kitty reply for {path.name}")
        chunk = os.read(fd, 1024)
        if not chunk:
            raise EOFError("terminal closed before the Kitty reply")
        reply.extend(chunk)
    if b"i=1073741823;" not in reply:
        raise RuntimeError(f"unexpected reply {reply!r}")
    return b";OK" in reply


def main():
    if os.geteuid() == 0 or not sys.stdin.isatty() or not sys.stdout.isatty():
        sys.exit("Run as a regular user on a bcon terminal")
    fd = sys.stdin.fileno()
    settings = termios.tcgetattr(fd)
    try:
        tty.setraw(fd)
        with tempfile.NamedTemporaryFile(dir="/dev/shm", delete=False) as f:
            path = Path(f.name)
            f.write(b"RGB")
        try:
            if transmit(path, width=2) or not path.exists():
                raise RuntimeError("invalid range was accepted or removed")
            if not transmit(path) or path.exists():
                raise RuntimeError("valid image was rejected or not removed")
            if transmit(path):
                raise RuntimeError("missing object was accepted")
        finally:
            path.unlink(missing_ok=True)
        if len(sys.argv) == 2:
            foreign = Path(sys.argv[1])
            if foreign.parent != Path("/dev/shm") or foreign.stat().st_uid == os.getuid():
                raise ValueError("expected a different owner's disposable /dev/shm fixture")
            if transmit(foreign) or not foreign.exists():
                raise RuntimeError("foreign object was accepted or removed")
    finally:
        termios.tcsetattr(fd, termios.TCSANOW, settings)
        sys.stdout.write("\033_Ga=d,d=I,i=1073741823,q=2;\033\\")
        sys.stdout.flush()
    print("Kitty shared memory checks passed")


if __name__ == "__main__":
    main()
