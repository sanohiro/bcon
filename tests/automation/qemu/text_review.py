"""Capture static text and edited symbol rows on the QEMU guest VT."""
import argparse
from pathlib import Path
import time
import unicodedata

from PIL import ImageChops

from run import machine

TEXT = [
    "編集 警告 認識 機能 構築 漢字 読書 資料 繊細 ぬ め 目 日 量 鬱",
    "東京駅の乗換案内を検索。設定を確認してから、次へ進みます。",
    "let file_01 = (width + 1) / 2;   // 境界と余白を確認",
    "Il1| 0O8B rn m w i @# {} [] () -> => !== === gypqj .,:; /",
    "A日B語C「、。」 x\u0301X x\u0323X か\u3099  ╭─┬─╮ ┏━┳━┓ ╔═╦═╗",
    "\ue0b0\ue0b1 \uf07b src  \uf07bx  😀 🖥︎ 🖥️ 🇯🇵 👩‍💻 ✌🏽 1️⃣",
]
SHAPES = [
    "┌─┬─┐ ╭─╮ ┏━┳━┓ ╔═╦═╗ ╞═╪═╡ ┄┄ ╱╲╳ ▀▄ ▌▐ ▚▞ ░▒▓ ⣿",
    "│ │ │ │ │ ┃ ┃ ┃ ║ ║ ║",
    "└─┴─┘ ╰─╯ ┗━┻━┛ ╚═╩═╝",
    "".join(map(chr, range(0xe0b0, 0xe0b8))) + "  \uf07b src  \uf07bx  \033[1m\uf07bx\033[m",
]


def rows(lines, styles):
    return [f"\033[0;{style}m{line}\033[K\033[m" for style in styles for line in lines]


def joined(image, w, h):
    """Follow the top and left strokes across the first light box."""
    x, y = 8 + w // 2, 8 + h // 2
    black = image.convert("L").load()
    return (all(black[i, y] < 32 for i in range(x, x + 4 * w)) and
            all(black[x, j] < 32 for j in range(y, y + 2 * h)))


def check_box(image, w, h):
    if not joined(image, w, h):
        raise AssertionError("Interrupted light box")
    # Negative controls for a missing column and a shifted center row.
    cut = image.copy()
    cut.paste("white", (8 + w, 8, 9 + w, 8 + h))
    shifted = image.copy()
    box = (8, 8 + h, 8 + 5 * w, 8 + 2 * h)
    shifted.paste("white", box)
    shifted.paste(image.crop(box), (8 + w, 8 + h))
    if joined(cut, w, h) or joined(shifted, w, h):
        raise AssertionError("Missed broken box")


def check_decorations(image):
    # The 16px fixture starts each run after a six-column SGR label.
    # Include the spaces between samples so a glyph cannot fake a full line.
    pixels = image.convert("L")
    for first, ink in [(0, 0), (12, 255)]:
        for row, offset in [(0, 10), (4, 0), (5, 10), (6, 0), (11, 0), (11, 10)]:
            y = 8 + (first + row) * 20 + offset
            expected = 255 - ink if row in (5, 6) else ink
            strip = pixels.crop((68, y, 248, y + 1))
            if strip.getextrema() != (expected, expected):
                raise AssertionError(f"Interrupted decoration at y={y}")
        y = 8 + (first + 7) * 20
        background = 255 - ink
        if pixels.crop((68, y, 248, y + 40)).getextrema() != (background, background):
            raise AssertionError("Hidden cells painted decorations")


def sextant_lines():
    chars = {0: " ", 21: "▌", 42: "▐", 63: "█"}
    for cp in range(0x1fb00, 0x1fb3c):
        parts = unicodedata.name(chr(cp)).split("-")[1]
        chars[sum(1 << (int(i) - 1) for i in parts)] = chr(cp)
    lines = ["".join(chars[i] for i in range(n, n + 16)) + " X" for n in range(0, 64, 16)]
    steps = "".join(chars[i] for i in (1, 3, 7, 15, 31, 63, 62, 60, 56, 48, 32, 0) * 3)
    return lines + [steps, "▁▂▃▄▅▆▇█ ▌▐ ▚▞"]


def check_sextants(image, cursor, w, h):
    pixels = image.convert("L").load()
    block = cursor.convert("L").load()
    # Mask 9 has the top left and middle right bits set.
    ink, paper = block[8 + 9*w, 8], block[8 + 10*w - 1, 8]
    if ink == paper or (ink, paper) == (0, 255):
        raise AssertionError("Missing block cursor or sextant")
    for mask in range(64):
        x, y = 8 + mask % 16 * w, 8 + mask // 16 * h
        for j in range(h):
            row = (j >= (h + 1) // 3) + (j >= (2*h + 1) // 3)
            for i in range(w):
                filled = mask & (1 << (2*row + (i >= (w + 1) // 2)))
                expected = 0 if filled else 255
                if (pixels[x+i, y+j] != expected or pixels[x+i, y+j+6*h] != 255 - expected
                        or (mask == 9 and block[x+i, y+j] != (ink if filled else paper))):
                    raise AssertionError(f"Wrong sextant {mask} at {i},{j} in {w}x{h}")
    for offset, height in [(0, 1), (h // 2, 1), (h, h)]:
        y = 8 + 12*h + offset
        strip = image.convert("L").crop((8, y, 8 + 16*w, y + height))
        expected = 255 if offset == h else 0
        if strip.getextrema() != (expected, expected):
            raise AssertionError(f"Sextant decoration at y={y}")


def check_strips(image, cursor, w, h):
    pixels = image.convert("L").load()
    block = cursor.convert("L").load()
    # The last column contains the right eighth, under the block cursor.
    x0 = 8 + 18*w
    paper, ink = block[x0, 8], block[x0+w-1, 8]
    if ink == paper or (ink, paper) == (0, 255):
        raise AssertionError("Missing cursor or right eighth")
    for col in range(19):
        x = 8 + col*w
        for j in range(h):
            for i in range(w):
                if col < 8:
                    filled = j >= ((7-col)*h + 4) // 8
                elif col < 15:
                    filled = i < ((col-7)*w + 4) // 8
                elif col == 15:
                    filled = j < (h+1) // 2
                elif col == 16:
                    filled = i >= (w+1) // 2
                elif col == 17:
                    filled = j < (h+4) // 8
                else:
                    filled = i >= (7*w+4) // 8
                expected = 0 if filled else 255
                if (pixels[x+i, 8+j] != expected or pixels[x+i, 8+j+h] != 255-expected
                        or (col == 18 and block[x+i, 8+j] != (ink if filled else paper))):
                    raise AssertionError(f"Block {col} at {i},{j} in {w}x{h}")


STRAIGHT = ("─━│┃" + "".join(map(chr, range(0x250c, 0x254c))) +
            "".join(map(chr, range(0x2550, 0x256d))) + "".join(map(chr, range(0x2574, 0x2580))))


def line_arms(ch):
    """Decode Unicode names independently of the renderer's direction table."""
    words = unicodedata.name(ch).removeprefix("BOX DRAWINGS ")
    words = words.replace("HORIZONTAL", "LEFT RIGHT").replace("VERTICAL", "UP DOWN")
    styles = {"SINGLE": "LIGHT", "LIGHT": "LIGHT", "HEAVY": "HEAVY", "DOUBLE": "DOUBLE"}
    default = styles.get(words.split()[0])
    arms = {}
    for part in words.split(" AND "):
        tokens = part.split()
        style = next((styles[token] for token in tokens if token in styles), default)
        for direction in tokens:
            if direction not in styles:
                arms[direction] = style
    return arms


def check_line_edges(image, w, h):
    pixels = image.convert("L").load()
    profiles = {}
    for i, ch in enumerate(STRAIGHT):
        x, y = 8 + (i % 24)*w, 8 + (i // 24)*h
        arms = line_arms(ch)
        for direction, dx, dy in [("LEFT", 0, None), ("RIGHT", w-1, None),
                                  ("UP", None, 0), ("DOWN", None, h-1)]:
            if dx is None:
                edge = tuple(pixels[x+j, y+dy] for j in range(w))
            else:
                edge = tuple(pixels[x+dx, y+j] for j in range(h))
            style = arms.get(direction)
            runs = sum(v == 0 and (j == 0 or edge[j-1] != 0) for j, v in enumerate(edge))
            expected = 2 if style == "DOUBLE" else int(style is not None)
            key = (dx is None, style)
            if runs != expected or edge != profiles.setdefault(key, edge):
                raise AssertionError(f"{ch} {direction} {style} at {w}x{h}: {edge}")


def check_wide_lines(image, cursor, w, h):
    # A double-width glyph must have the same profile as its single-width neighbors.
    for row, strokes in enumerate((1, 2, 1)):
        y = 8 + row*h
        reference = [image.getpixel((8+w, y+j)) for j in range(h)]
        ink = [rgb == (255, 255, 255) for rgb in reference]
        if sum(on and (i == 0 or not ink[i-1]) for i, on in enumerate(ink)) != strokes:
            raise AssertionError(f"Missing reference stroke in row {row}")
        for x in range(8+w, 8+5*w):
            if any(image.getpixel((x, y+j)) != rgb for j, rgb in enumerate(reference)):
                raise AssertionError(f"Broken OSC 66 line in row {row} at x={x}")
    left, right = 8+2*w, 8+4*w
    if ImageChops.difference(image, cursor).getbbox() != (left, 8, right, 8+h):
        raise AssertionError("Wrong cursor width on OSC 66 line")
    for y in range(8, 8+h):
        expected = cursor.getpixel((left, y))
        if any(cursor.getpixel((x, y)) != expected for x in range(left, right)):
            raise AssertionError("Interrupted wide stroke under cursor")
    if len(set(cursor.crop((left, 8, right, 8+h)).tobytes())) < 2:
        raise AssertionError("Missing stroke under cursor")


def check_blink(guest, show, clear):
    # Observe both phases instead of assuming a specific blink start time.
    data = clear + "\033[38;2;255;255;255;48;2;0;90;200;5mA🬀🬁🬂B\033[m"
    frame = show("blink", data)
    phases = set()
    for i in range(16):
        band = frame.crop((8, 8, 58, 28)).convert("RGB")
        visible = band.crop((0, 0, 10, 20)).getextrema()[0][1] > 0
        phases.add(visible)
        if not visible and band.getextrema() != ((0, 0), (90, 90), (200, 200)):
            raise AssertionError("Blink removed a sextant background")
        if len(phases) == 2:
            return
        time.sleep(.12)
        frame = guest.frame(f"blink-{i}")
    raise AssertionError("Did not see both blink phases")


def capture(guest, output):
    # Write only to the worker's PTY in this disposable guest.
    tty = guest.shell("ps -eo tty,args | awk '/^pts.*python3 .*worker.py/{print $1;exit}'").strip()
    if not tty.startswith("pts/") or not tty[4:].isdigit():
        raise RuntimeError(f"Missing worker PTY: {tty!r}")

    def show(label, data):
        (output / (label + ".ansi")).write_bytes(data.encode())
        guest.shell("cat >/dev/" + tty, data.encode())
        time.sleep(.5)
        return guest.frame(label)

    clear = "\033[?25l\033[H\033[2J"
    light = "38;2;0;0;0;48;2;255;255;255"
    dark = "38;2;255;255;255;48;2;0;0;0"
    text = rows(TEXT, [f"{weight};{colors}" for colors in (light, dark) for weight in (22, 1)])
    text += ["\033[107;30mfn main() {\033[K", "    let width = cols / 2;  \033[90m// 桁数を確認\033[K",
             '\033[30m    println!("警告 {width}");\033[K', "}\033[K", "\033[7m  src/main.rs   編集中   16:4 \033[K\033[m"]
    show("text", clear + "\r\n".join(text))
    sample = "A│╭═▒\ue0b0\ue0b1B  A│╭═▒\ue0b0\ue0b1B"
    styles = ["9", "4", "4:2", "4:3", "53", "7;9", "7;53", "8;9", "8;53",
              "4;58;2;250;70;30", "0", "9;53"]
    lines = [f"{code:4}  \033[{code}m{sample}" for code in styles]
    decorated = rows(lines, [light, dark])
    original = show("decorations", clear + "\r\n".join(decorated))
    check_decorations(original)
    edited = show("decorations-edit", "\033[H\033[2Kchanged")
    restored = show("decorations-restore", "\033[H" + decorated[0])
    if edited.tobytes() == original.tobytes() or restored.tobytes() != original.tobytes():
        raise AssertionError("Strikethrough did not change and restore")

    check_blink(guest, show, clear)
    shapes = rows(SHAPES, [light, dark, "38;2;245;250;255;48;2;27;68;107"])
    for size, keys in [(16, ""), (12, "ctrl+minus " * 2), (20, "ctrl+equal " * 4)]:
        if keys:
            guest.keys(keys)
            time.sleep(.5)
        label = f"symbols-{size}"
        w, h = {12: (7, 16), 16: (10, 20), 20: (12, 25)}[size]
        wide = [f"X{ch}\033]66;w=2;{ch}\a{ch}X" for ch in "━═─"]
        image = show(f"wide-{size}", clear + "\r\n".join(rows(wide, [dark])))
        cursor = show(f"wide-{size}-cursor", "\033[1;3H\033[2 q\033[?25h")
        check_wide_lines(image, cursor, w, h)
        strips = rows(["▁▂▃▄▅▆▇█▏▎▍▌▋▊▉▀▐▔▕ X"], [light, dark])
        bars = show(f"strips-{size}", clear + "\r\n".join(strips))
        cursor = show(f"strips-{size}-cursor", "\033[1;19H\033[2 q\033[?25h")
        restored = show(f"strips-{size}-restore", "\033[?25l")
        if restored.tobytes() != bars.tobytes():
            raise AssertionError("Block strips did not restore after hiding cursor")
        check_strips(bars, cursor, w, h)
        chart = [STRAIGHT[i:i+24] for i in range(0, len(STRAIGHT), 24)]
        chart += ["┏━━┳━━┓ ┍━━┯━━┑ ╔══╦══╗ ╒══╤══╕ ╓──╥──╖",
                  "┃  ┃  ┃ │  │  │ ║  ║  ║ │  │  │ ║  ║  ║",
                  "┣━━╋━━┫ ┝━━┿━━┥ ╠══╬══╣ ╞══╪══╡ ╟──╫──╢",
                  "┗━━┻━━┛ ┕━━┷━━┙ ╚══╩══╝ ╘══╧══╛ ╙──╨──╜"]
        boxes = show(f"lines-{size}", clear + "\r\n".join(rows(chart, [light, dark])))
        check_line_edges(boxes, w, h)
        cursor = show(f"lines-{size}-cursor", "\033[6;25H\033[2 q\033[?25h")
        corner = (8 + 24*w, 8 + 5*h, 8 + 25*w, 8 + 6*h)
        if ImageChops.difference(boxes, cursor).getbbox() != corner:
            raise AssertionError("Block cursor did not cover exactly the mixed corner")
        restored = show(f"lines-{size}-restore", "\033[?25l")
        if restored.tobytes() != boxes.tobytes():
            raise AssertionError("Box corner did not restore after hiding cursor")
        lines = sextant_lines()
        samples = rows(lines, [light, dark]) + rows(lines[:1], ["9;53;" + light, "8;9;53;" + light])
        six = show(f"sextants-{size}", clear + "\r\n".join(samples))
        cursor = show(f"sextants-{size}-cursor", "\033[1;10H\033[2 q\033[?25h")
        restored = show(f"sextants-{size}-restore", "\033[?25l")
        if restored.tobytes() != six.tobytes():
            raise AssertionError("Sextant did not restore after hiding cursor")
        check_sextants(six, cursor, w, h)
        original = show(label, clear + "\r\n".join(shapes))
        check_box(original, w, h)
        for i in (0, 1, 3):
            home = f"\033[{i+1};1H"
            edited = show(f"{label}-edit-{i}", home + "\033[2K edited")
            restored = show(f"{label}-restore-{i}", home + shapes[i])
            if edited.tobytes() == original.tobytes() or restored.tobytes() != original.tobytes():
                raise AssertionError(f"Row {i} did not change and restore at {size}px")
        show(label + "-cursor", "\033[4;2H\033[2 q\033[?25h")
        guest.pointer(10, 15, "left")
        guest.pointer(156, 15)
        guest.pointer(156, 15, "left", False)
        time.sleep(.4)
        guest.frame(label + "-selection")
        guest.pointer(10, 15, "left")
        guest.pointer(10, 15, "left", False)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    output = parser.parse_args().output.resolve()
    output.mkdir(parents=True)
    with machine(output) as guest:
        guest.upload()
        capture(guest, output)
