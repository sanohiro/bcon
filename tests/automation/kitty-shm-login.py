#!/usr/bin/env python3
"""Check Kitty image transfers in a logged-in bcon pane with default settings."""
import base64
import os
from pathlib import Path
import select
import sys
import tempfile
import termios
import time
import tty


def transmit(path, *, width=1, probe=False, medium="s"):
    # casty probes with a slash-prefixed POSIX name and waits for this exact ID.
    params = "a=q,t=s,f=100" if probe else f"a=t,t={medium},f=24,s={width},v=1"
    image_id = 0x7CA58 if probe else 1073741823
    source = path
    if medium == "s":
        source = "/" + path.name if probe else path.name
    name = base64.b64encode(os.fsencode(source)).decode()
    request = f"\033_G{params},i={image_id};{name}\033\\"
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
    prefix = f"\033_Gi={image_id};".encode()
    if not reply.startswith(prefix):
        raise RuntimeError(f"unexpected reply {reply!r}")
    return reply == prefix + b"OK\033\\"


def main():
    if os.geteuid() == 0 or not sys.stdin.isatty() or not sys.stdout.isatty():
        sys.exit("Run as a regular user on a bcon terminal")
    fd = sys.stdin.fileno()
    settings = termios.tcgetattr(fd)
    try:
        tty.setraw(fd)
        with tempfile.NamedTemporaryFile(dir="/dev/shm", prefix="casty-", delete=False) as f:
            path = Path(f.name)
            f.write(base64.b64decode(
                "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9Q"
                "DwADhgGAWjR9awAAAABJRU5ErkJggg=="))
        try:
            if not transmit(path, probe=True) or path.exists():
                raise RuntimeError("casty PNG probe was rejected or not removed")
        finally:
            path.unlink(missing_ok=True)
        with tempfile.NamedTemporaryFile(dir="/dev/shm", delete=False) as f:
            path = Path(f.name)
            f.write(b"RGB")
        try:
            if transmit(path, probe=True) or not path.exists():
                raise RuntimeError("invalid PNG was accepted or removed")
            if transmit(path, width=2) or not path.exists():
                raise RuntimeError("invalid range was accepted or removed")
            if not transmit(path) or path.exists():
                raise RuntimeError("valid image was rejected or not removed")
            if transmit(path):
                raise RuntimeError("missing object was accepted")
        finally:
            path.unlink(missing_ok=True)
        with tempfile.TemporaryDirectory(dir=Path.home()) as home:
            image = Path(home) / "frame"
            image.write_bytes(b"RGB")
            if not transmit(image, medium="f") or not image.exists():
                raise RuntimeError("home directory image rejected or removed")
            link = Path(home) / "link"
            link.symlink_to(image)
            if not transmit(link, medium="f") or not link.is_symlink():
                raise RuntimeError("home directory image symlink rejected or removed")
        with tempfile.TemporaryDirectory(dir="/tmp") as temp:
            for name, retained in (("tty-graphics-protocol-frame", False), ("keep", True)):
                image = Path(temp) / name
                image.write_bytes(b"RGB")
                if not transmit(image, medium="t") or image.exists() != retained:
                    raise RuntimeError(f"unexpected temporary image handling for {name}")
        if len(sys.argv) >= 2:
            foreign = Path(sys.argv[1])
            if foreign.parent != Path("/dev/shm") or foreign.stat().st_uid == os.getuid():
                raise ValueError("expected a different owner's disposable /dev/shm fixture")
            if transmit(foreign) or not foreign.exists():
                raise RuntimeError("foreign object was accepted or removed")
        if len(sys.argv) == 3:
            private = Path(sys.argv[2])
            if not private.exists() or os.access(private, os.R_OK) or transmit(private, medium="f"):
                raise RuntimeError("private file missing or readable")
    finally:
        termios.tcsetattr(fd, termios.TCSANOW, settings)
        sys.stdout.write("\033_Ga=d,d=I,i=1073741823,q=2;\033\\")
        sys.stdout.flush()
    print("Kitty image transfer checks passed")


if __name__ == "__main__":
    main()
