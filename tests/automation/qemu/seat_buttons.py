"""Disposable amd64 guest only. Inject mouse buttons, motion and wheel reports."""
import fcntl
import os
from pathlib import Path
import signal
import struct
import sys
import time


def mouse(product, axes=(0, 1)):
    fd = os.open("/dev/uinput", os.O_WRONLY)
    for request, values in [(100, (1, 2)), (101, (272, 273)), (102, axes)]:
        for value in values:
            fcntl.ioctl(fd, 0x40045500 | request, value)
    fcntl.ioctl(fd, 0x405c5503, struct.pack("4H80sI", 3, 1, product, 1, b"bcon test mouse", 0))
    fcntl.ioctl(fd, 0x5501)
    return fd


if sys.argv[1:] == ["motion"]:
    fd = mouse(1)
    time.sleep(1.4)
    for load in ("idle", "scroll", "jp"):
        if load != "idle":
            Path("load").write_text(load)
        time.sleep(.35)
        start = time.monotonic()
        for i in range(3000):
            # Ten complete sweeps per load. A half sweep left over from
            # the previous phase can pin the pointer against the edge.
            delta = 1 if i % 300 < 150 else -1
            os.write(fd, struct.pack("llHHi", 0, 0, 2, 0, delta) + struct.pack("llHHi", 0, 0, 0, 0, 0))
            time.sleep(max(0, start + (i + 1)*.001 - time.monotonic()))
        print(load, int(start*1e6), int(time.monotonic()*1e6))
        time.sleep(.2)
    Path("load").unlink()
    # Push past the right edge, then keep moving outwards. The application
    # still receives motion, but the hardware cursor should stay put.
    for label, delta, count in (("seek", 30, 150), ("edge", 1, 250), ("return", -1, 100)):
        start = time.monotonic()
        for i in range(count):
            os.write(fd, struct.pack("llHHi", 0, 0, 2, 0, delta) + struct.pack("llHHi", 0, 0, 0, 0, 0))
            time.sleep(max(0, start + (i + 1)*.001 - time.monotonic()))
        print(label, int(start*1e6), int(time.monotonic()*1e6))
        time.sleep(.2)
    os.close(fd)
    sys.exit()

if sys.argv[1:] == ["tabs"]:
    fd = mouse(6, (0, 1, 6, 12))
    time.sleep(1.4)
    # Two horizontal notches. The first report changes focus and leaves
    # half a notch for the next report on the same strip.
    for amount in (-180, -60):
        for code, value in ((12, amount), (6, -1)):
            os.write(fd, struct.pack("llHHi", 0, 0, 2, code, value))
        os.write(fd, struct.pack("llHHi", 0, 0, 0, 0, 0))
        time.sleep(.15)
    os.close(fd)
    sys.exit()

if sys.argv[1:] == ["wheel"]:
    # REL_WHEEL_HI_RES reports 120 units per notch. The first mouse
    # disappears halfway through a notch. Only the second completes one.
    first, second = (mouse(i, (0, 1, 8, 11)) for i in (4, 5))
    time.sleep(1.4)
    for device, complete in ((first, False), (second, False), (second, True)):
        os.write(device, struct.pack("llHHi", 0, 0, 2, 11, 60))
        if complete:
            os.write(device, struct.pack("llHHi", 0, 0, 2, 8, 1))
        os.write(device, struct.pack("llHHi", 0, 0, 0, 0, 0))
        time.sleep(.2)
        if not complete:
            assert not Path("events").read_bytes(), "partial notch escaped"
        if device == first:
            os.close(first)
    # Another notch split into sixths must not get stuck at 0.999... .
    for i in range(6):
        os.write(second, struct.pack("llHHi", 0, 0, 2, 11, 20))
        if i == 5:
            os.write(second, struct.pack("llHHi", 0, 0, 2, 8, 1))
        os.write(second, struct.pack("llHHi", 0, 0, 0, 0, 0))
        time.sleep(.04)
    time.sleep(.2)
    # Two isolated half-notches should not combine into a third report.
    for _ in range(2):
        os.write(second, struct.pack("llHHi", 0, 0, 2, 11, 60)
                 + struct.pack("llHHi", 0, 0, 0, 0, 0))
        time.sleep(.75)
    assert Path("events").read_bytes().count(b"M") == 2, "stale wheel fraction"
    os.close(second)
    sys.exit()

if len(sys.argv) == 2:
    pid = int(sys.argv[1])
    assert Path(f"/proc/{pid}/comm").read_text().strip() == "bcon"
    fd = mouse(3)
    time.sleep(1.4)

    def report(kind, code, value):
        for event in ((kind, code, value), (0, 0, 0)):
            os.write(fd, struct.pack("llHHi", 0, 0, *event))

    report(1, 272, 1)
    time.sleep(.4)
    assert b"M" in Path("events").read_bytes()
    os.kill(pid, signal.SIGSTOP)
    try:
        report(1, 272, 0)
        for i in range(8192):
            report(2, 0, 1 if i % 2 else -1)
    finally:
        os.kill(pid, signal.SIGCONT)
    time.sleep(1)
    assert b"m" in Path("events").read_bytes(), "button still down before device removal"
    os.close(fd)
    sys.exit()

first, second = mouse(1), mouse(2)
time.sleep(1.3)
for device in (first, second):
    for event in ((1, 272, 1), (0, 0, 0)):
        os.write(device, struct.pack("llHHi", 0, 0, *event))
    time.sleep(.15)
os.close(first)
time.sleep(.35)
with open("events", "rb") as stream:
    partial = stream.read()
os.close(second)
assert partial.count(b"M") == 1 and b"m" not in partial, partial
