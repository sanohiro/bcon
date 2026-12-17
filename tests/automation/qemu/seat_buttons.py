"""Disposable amd64 guest only. Disconnect two mice holding the same button."""
import fcntl
import os
import struct
import time


def mouse(product):
    fd = os.open("/dev/uinput", os.O_WRONLY)
    for request, values in [(100, (1, 2)), (101, (272, 273)), (102, (0, 1))]:
        for value in values:
            fcntl.ioctl(fd, 0x40045500 | request, value)
    fcntl.ioctl(fd, 0x405c5503, struct.pack("4H80sI", 3, 1, product, 1, b"bcon test mouse", 0))
    fcntl.ioctl(fd, 0x5501)
    return fd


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
