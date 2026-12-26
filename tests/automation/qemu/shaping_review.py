"""Capture the same ligatures and marks as report_shaping_positions on a guest VT."""
import argparse
import hashlib
from pathlib import Path
import time

from run import machine
from text_review import rows


def capture(guest, output):
    tty = guest.shell("ps -eo tty,args | awk '/^pts.*python3 .*worker.py/{print $1;exit}'").strip()
    if not tty.startswith("pts/") or not tty[4:].isdigit():
        raise RuntimeError(f"Missing worker PTY: {tty!r}")

    def show(label, data):
        (output / (label + ".ansi")).write_bytes(data.encode())
        guest.shell("cat >/dev/" + tty, data.encode())
        time.sleep(.4)
        return guest.frame(label)

    lines = [
        "-> => === !== ffi   x\u0301X x\u0323X   A日B語C「かな」",
        "if (x !== y) a->b;  // 関数と引数",
        "let f = x => x === 0;  // 境界の確認",
        "-\033[38;2;155;88;220m>  =\033[38;2;50;155;155m>  !\033[38;2;210;105;75m==",
    ]
    colors = ["38;2;0;0;0;48;2;255;255;255", "38;2;255;255;255;48;2;0;0;0"]
    text = rows(lines, [f"{style};{color}" for color in colors for style in (22, 1, 3)])
    original = show("shaping", "\033[?25l\033[H\033[2J" + "\r\n".join(text))
    for col in (1, 2, 4, 5, 21, 22, 24, 25):
        show(f"cursor-{col}", f"\033[1;{col}H\033[2 q\033[?25h")
    restored = show("restored", "\033[?25l")
    if original.tobytes() != restored.tobytes():
        raise AssertionError("Cursor motion changed the original line")
    # End the selection partway through the second operator.
    width = int(guest.shell(f"stty -F /dev/{tty} size").split()[1])
    cell = round((original.width - 16) / width)
    guest.pointer(9, 15, "left")
    guest.pointer(8 + 4 * cell - 2, 15)
    guest.pointer(8 + 4 * cell - 2, 15, "left", False)
    time.sleep(.4)
    selection = guest.frame("selection")
    guest.pointer(9, 15, "left")
    guest.pointer(9, 15, "left", False)
    guest.keys("ctrl+shift+f equal ret")
    time.sleep(.4)
    search = guest.frame("search")
    for name, image in [("selection", selection), ("search", search)]:
        region = (8, 8, 8 + 10 * cell, 26)
        if image.crop(region).tobytes() == original.crop(region).tobytes():
            raise AssertionError(f"No visible {name} on the first line")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("font", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True)
    data = args.font.read_bytes()
    (output / "font.txt").write_text(f"{args.font.resolve()} {hashlib.sha256(data).hexdigest()}\n")
    with machine(output) as guest:
        guest.shell("cat >review.ttf", data)
        guest.shell("""sed -i 's|^main = .*|main = "/home/tester/review.ttf"|' .config/bcon/config.toml""")
        guest.upload(calibrate=False)
        capture(guest, output)
