#!/usr/bin/python3
"""Drive a real bcon on VKMS, pausing after each synchronized Kitty frame."""
import base64
from pathlib import Path
import subprocess
import time


def display(text):
    print(text, end="", flush=True)


display("\033[?25l\033[H\033[2Jstatus")
for i in range(16):
    while not Path(f"go-{i}").exists():
        time.sleep(.02)
    display("\033[?2026h")
    if i in (2, 3, 6):
        display(f"\033[Hchanged{i}")
    if i == 7:
        display("\033[15;32Hsubtitle 日本語 😀")
    if i == 9:
        display("\033[H\033[?25h")
    if i == 10:
        display("\033[?25l\033[15;32H\033[K")
    if i >= 11:
        # Three disjoint edits cross both retired buffers. Then force GL
        # with transparent pixels at the bottom right and restore opacity.
        x, y = (982, 493) if i >= 14 else (120 + (i - 11) * 25, 80 + (i - 11) * 9)
        color = bytes([i, 210, 40, 0 if i == 14 else 255])
        data = base64.b64encode(color * 18 * 7).decode()
        display(f"\033_Ga=f,q=2,i=77,r=1,X=1,x={x},y={y},f=32,s=18,v=7;{data}\033\\")
    if i in (0, 1, 3, 4, 5, 6, 8):
        display("\033[6;1H")
        data = base64.b64encode(bytes([i * 28, 20, 150]) * 1000 * 500).decode()
        header = f"a=T,f=24,s=1000,v=500,i=77,C=1,z={1 if i < 4 else -1},"
        for start in range(0, len(data), 4096):
            more = int(start + 4096 < len(data))
            display(f"\033_G{header}q=2,m={more};{data[start:start+4096]}\033\\")
            header = ""
    display("\033[?2026l")
for i, name in enumerate(("text", "pointer", "wait", "default", "crosshair") * 2):
    while not Path(f"shape-{i}").exists():
        time.sleep(.02)
    display(f"\033]22;{name}\007")
while not Path("start-yazi").exists():
    time.sleep(.02)
display("\033_Ga=d,d=A,q=2;\033\\\033[2J\033[H\033[?25h")
subprocess.run(["yazi", "images"], check=True)
Path("yazi-done").touch()
time.sleep(30)
