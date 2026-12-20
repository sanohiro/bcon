"""Exercise the console prompt inside a disposable guest's private mount and UTS namespaces."""
import os
from pathlib import Path
import pty
import select
import signal
import socket
import subprocess
import time


def expect(fd, suffix):
    data = b""
    deadline = time.monotonic() + 5
    while not data.endswith(suffix):
        assert select.select([fd], [], [], max(0, deadline - time.monotonic()))[0], data
        data += os.read(fd, 4096)
    return data


def check(plain):
    Path("/run/test-login.defs").write_text("LOGIN_PLAIN_PROMPT yes\n" if plain else "")
    if plain:
        # Hide login only from this test. The guest and its other VTs keep their binary.
        subprocess.run(["mount", "--bind", "/run/test-login.defs", "/bin/login"], check=True)
    pid, fd = pty.fork()
    if not pid:
        os.execl("/usr/local/bin/bcon", "bcon", "--console-prompt")
    try:
        if plain:
            expect(fd, b"Press Enter to retry.\r\n")
            subprocess.run(["umount", "/bin/login"], check=True)
            os.write(fd, b"discarded\n")
            assert expect(fd, b"login: ") == b"discarded\r\nlogin: "
        else:
            assert expect(fd, b"login: ") == b"vt-test login: "
            for interrupt in [b"\x03", b"\x1c"] * 3:
                os.write(fd, b"partial")
                expect(fd, b"partial")
                os.write(fd, interrupt)
                expect(fd, b"\r\nvt-test login: ")
        os.write(fd, b"\x04")
        assert os.waitpid(pid, 0)[1] == 0
    finally:
        os.close(fd)


# The QEMU harness creates both namespaces before passing this script on stdin.
if __name__ != "__main__" or __file__ != "<stdin>" or any(
    os.readlink(f"/proc/self/ns/{kind}") == os.readlink(f"/proc/1/ns/{kind}")
    for kind in ("mnt", "uts")
):
    raise SystemExit("Run through console-recovery prompt in a disposable guest")
signal.alarm(20)
socket.sethostname(b"vt-test.example.org")
Path("/run/test-login.defs").touch(mode=0o644)
subprocess.run(["mount", "--bind", "/run/test-login.defs", "/etc/login.defs"], check=True)
check(True)
check(False)
