"""Guest-only Linux uinput multitouch device. Exercise libinput's two-finger scroll."""
import fcntl
import os
import struct
import time
import sys

# Linux input-event-codes.h and uinput.h (amd64).
EV_KEY, EV_ABS = 1, 3
BTN_LEFT, BTN_FINGER, BTN_TOUCH, BTN_DOUBLE = 272, 325, 330, 333
X, Y, SLOT, MT_X, MT_Y, TRACK = 0, 1, 47, 53, 54, 57
fd = os.open("/dev/uinput", os.O_WRONLY)


def enable(request, values):
    for value in values:
        fcntl.ioctl(fd, 0x40045500 | request, value)


def event(kind, code, value):
    os.write(fd, struct.pack("llHHi", 0, 0, kind, code, value))


def swipe(start, step, frames=36):
    event(EV_KEY, BTN_TOUCH, 1)
    event(EV_KEY, BTN_DOUBLE, 1)
    for i in range(frames):
        for slot in range(2):
            event(EV_ABS, SLOT, slot)
            if not i:
                event(EV_ABS, TRACK, start + slot)
                event(EV_ABS, MT_X, 450 + slot*200)
            event(EV_ABS, MT_Y, start + i*step)
        event(EV_ABS, X, 450)
        event(EV_ABS, Y, start + i*step)
        if i == 1:
            first_motion = time.monotonic_ns()
        event(0, 0, 0)
        if "partial" in sys.argv and step < 0 and i == 6:
            open("partial-touch", "w").close()
            while not os.path.exists("continue-touch"):
                time.sleep(.02)
        time.sleep(.012)
    event(EV_KEY, BTN_TOUCH, 0)
    event(EV_KEY, BTN_DOUBLE, 0)
    for slot in range(2):
        event(EV_ABS, SLOT, slot)
        event(EV_ABS, TRACK, -1)
    event(0, 0, 0)
    return first_motion


def gesture(pinch):
    fingers = 2 if pinch else 3
    tool = BTN_DOUBLE if pinch else BTN_TRIPLE
    event(EV_KEY, BTN_TOUCH, 1)
    event(EV_KEY, tool, 1)
    # A vertical start followed by a longer sideways drift.
    turn = 9 if "turn" in sys.argv else 0
    for i in range(30):
        left = 530 - max(0, i - turn) * 13
        y = 320 - min(i, turn) * 13
        for slot in range(fingers):
            x = (430 - i*9 if slot == 0 else 670 + i*9) if pinch else left + slot*160
            event(EV_ABS, SLOT, slot)
            if not i:
                event(EV_ABS, TRACK, 15+slot)
            event(EV_ABS, MT_X, x)
            event(EV_ABS, MT_Y, y)
        event(EV_ABS, X, 430 - i*9 if pinch else left)
        event(EV_ABS, Y, y)
        event(0, 0, 0)
        time.sleep(.012)
    if "unplug" in sys.argv:
        os.close(fd)
        sys.exit()
    if "hold" in sys.argv:
        open("held-touch", "w").close()
        while not os.path.exists("release-touch"):
            time.sleep(.03)
    event(EV_KEY, BTN_TOUCH, 0)
    event(EV_KEY, tool, 0)
    for slot in range(fingers):
        event(EV_ABS, SLOT, slot)
        event(EV_ABS, TRACK, -1)
    event(0, 0, 0)


BTN_TRIPLE = 334
enable(100, [EV_KEY, EV_ABS])
enable(101, [BTN_LEFT, BTN_FINGER, BTN_TOUCH, BTN_DOUBLE, BTN_TRIPLE])
enable(110, [0, 2])  # INPUT_PROP_POINTER and INPUT_PROP_BUTTONPAD
for axis, maximum in [(X, 1100), (Y, 700), (SLOT, 4), (MT_X, 1100), (MT_Y, 700), (TRACK, 65535)]:
    enable(103, [axis])
    resolution = 10 if axis in (X, Y, MT_X, MT_Y) else 0
    fcntl.ioctl(fd, 0x401c5504, struct.pack("H2x6i", axis, 0, 0, maximum, 0, 0, resolution))
fcntl.ioctl(fd, 0x405c5503, struct.pack("4H80sI", 3, 1, 1, 1, b"bcon test touchpad", 0))
fcntl.ioctl(fd, 0x5501)
time.sleep(1.3)
if "response" in sys.argv:
    for i in range(40):
        step = (4 if i < 20 else 12) * (-1 if i % 2 == 0 else 1)
        start = swipe(350, step, frames=18)
        print(start, step)
        time.sleep(.16)
elif "swipe" in sys.argv or "pinch" in sys.argv:
    gesture("pinch" in sys.argv)
elif "tap" in sys.argv:
    event(EV_KEY, BTN_TOUCH, 1)
    event(EV_KEY, BTN_FINGER, 1)
    for axis, value in [(SLOT, 0), (TRACK, 1), (MT_X, 500), (MT_Y, 300), (X, 500), (Y, 300)]:
        event(EV_ABS, axis, value)
    event(0, 0, 0)
    time.sleep(.06)
    event(EV_KEY, BTN_TOUCH, 0)
    event(EV_KEY, BTN_FINGER, 0)
    event(EV_ABS, TRACK, -1)
    event(0, 0, 0)
else:
    swipe(570, -4 if "partial" in sys.argv else -12)
    time.sleep(.4)
    while not os.path.exists("scroll-back"):
        time.sleep(.1)
    swipe(80, 15)
time.sleep(.4)
os.close(fd)
