"""Rank changed glyphs in two matching, unscaled 8-bit bcon PNGs for visual review."""

import argparse
from collections import Counter
import json
import unicodedata


def layout(text, grid):
    if grid is not None:
        cols, rows = grid
        if min(grid) < 1:
            raise ValueError("grid dimensions must be positive")
        return [[("", 1)] * cols] * rows
    if not text or not text.strip("\n"):
        raise ValueError("expected a line of text")
    result = []
    for line in text.split("\n"):
        row = []
        for ch in line:
            if unicodedata.category(ch)[0] in "MC":
                raise ValueError("use --grid for clusters or control characters")
            row.append((ch, 2 if unicodedata.east_asian_width(ch) in "WF" else 1))
        result.append(row)
    return result


def profile(mask):
    """Measure a cell in integer luma contrast, independent of polarity."""
    mass = sx = sy = power = edges = 0
    width = len(mask[0])
    empty = [0] * width
    prev = empty
    for y, row in enumerate(mask):
        left = 0
        for x, value in enumerate(row):
            mass += value
            sx += x * value
            sy += y * value
            power += value * value
            edges += (value - left) ** 2 + (value - prev[x]) ** 2
            left = value
        edges += left ** 2
        prev = row

    edges += sum(value ** 2 for value in prev)

    # Count gaps between horizontal runs, averaged over all contrast
    # thresholds. Subtract the first rise at each threshold because
    # that starts the first stroke. Require three pixels of support.
    gaps = 0
    for x in range(1, width - 1):
        last = peak = 0
        for row in mask:
            run = min(row[x - 1:x + 2])
            gaps += max(0, run - last)
            peak = max(peak, run)
            last = run
        gaps -= peak
    if not mass:
        return 0, None, None, 0, None
    return mass, sx / mass, sy / mass, gaps, edges / power


def difference(before, after, background):
    def measure(rows):
        return profile([[abs(p - background) for p in row] for row in rows])

    def delta(a, b):
        return b - a if a is not None and b is not None else None

    mass, x, y, gaps, edge = measure(before)
    new_mass, nx, ny, new_gaps, new_edge = measure(after)
    change = sum(abs(a - b) for r, s in zip(before, after) for a, b in zip(r, s))
    return dict(change=change / 255, ink=(new_mass - mass) / 255, dx=delta(x, nx),
                dy=delta(y, ny), gaps=(new_gaps - gaps) / 255, edge=delta(edge, new_edge))


def compare(before, after, origin, cell, text=None, grid=None):
    if before.size != after.size:
        raise ValueError("PNG dimensions differ")
    for image in (before, after):
        # Converting integer grayscale to L clips every value above 255.
        if image.mode.startswith("I"):
            raise ValueError("use 8-bit PNG screenshots")
        if "A" in image.getbands() or "transparency" in image.info:
            if image.convert("RGBA").getchannel("A").getextrema()[0] != 255:
                raise ValueError("use opaque screenshots")
    x0, y0 = origin
    w, h = cell
    width, height = before.size
    if min(origin) < 0 or min(cell) < 1:
        raise ValueError("expected nonnegative origin and positive cell dimensions")
    if grid and (x0 + grid[0] * w > width or y0 + grid[1] * h > height):
        raise ValueError("grid outside image")
    lines = layout(text, grid)
    if y0 + len(lines) * h > height:
        raise ValueError("text outside image")

    changed = []
    for row, line in enumerate(lines):
        if not line:
            continue
        y = y0 + row * h
        length = w * sum(span for _, span in line)
        if x0 + length > width:
            raise ValueError(f"row {row + 1} outside image")
        box = x0, y, x0 + length, y + h
        a, b = (im.crop(box).convert("L").tobytes() for im in (before, after))
        if a == b:
            continue
        bg = Counter(a).most_common(1)[0][0]
        if bg != Counter(b).most_common(1)[0][0]:
            raise ValueError(f"row {row + 1} backgrounds differ or too little margin")
        offset = 0
        for ch, span in line:
            start = offset
            offset += span * w
            old, new = ([pixels[i + start:i + offset] for i in range(0, len(pixels), length)]
                        for pixels in (a, b))
            if old != new:
                changed.append(dict(char=ch, row=row + 1, col=start // w + 1,
                                    x=x0 + start, y=y, **difference(old, new, bg)))
    return sum(map(len, lines)), changed


def priority(item, metric):
    if metric == "gaps":
        return -item["gaps"]
    if metric == "shift":
        return (item["dx"] or 0) ** 2 + (item["dy"] or 0) ** 2
    return abs(item[metric] or 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before")
    parser.add_argument("after")
    parser.add_argument("--origin", type=int, nargs=2, metavar=("X", "Y"), default=(0, 0))
    parser.add_argument("--cell", type=int, nargs=2, required=True, metavar=("W", "H"))
    area = parser.add_mutually_exclusive_group(required=True)
    area.add_argument("--text", help="plain text as displayed, with precomposed CJK at double width")
    area.add_argument("--grid", type=int, nargs=2, metavar=("COLS", "ROWS"))
    parser.add_argument("--sort", choices=["change", "shift", "ink", "gaps", "edge"], default="change")
    parser.add_argument("--unique", action="store_true", help="show the highest ranked instance of each character")
    parser.add_argument("--limit", type=int, default=12, help="maximum results, 0 for all")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    if args.unique and args.grid:
        parser.error("--unique requires --text")
    if args.limit < 0:
        parser.error("limit must be nonnegative")
    try:
        from PIL import Image
    except ImportError:
        parser.error("install Pillow to read PNGs")
    try:
        with Image.open(args.before, formats=["PNG"]) as a, Image.open(args.after, formats=["PNG"]) as b:
            total, changes = compare(a, b, args.origin, args.cell, args.text, args.grid)
    except (OSError, ValueError) as e:
        parser.error(str(e))
    changes.sort(key=lambda item: priority(item, args.sort), reverse=True)
    shown = changes
    if args.unique:
        first = {}
        for item in changes:
            first.setdefault(item["char"], item)
        shown = list(first.values())
    shown = shown[:args.limit or None]
    if args.json:
        print(json.dumps(dict(total=total, changed=len(changes), glyphs=shown), ensure_ascii=False))
        return
    print(f"{len(changes)} of {total} positions changed")
    print("row,col   x,y        change       dx       dy      ink     gaps     edge text")
    for item in shown:
        pos = f"{item['row']},{item['col']}"
        xy = f"{item['x']},{item['y']}"
        values = ["      --" if item[k] is None else f"{item[k]:+8.3f}"
                  for k in ("change", "dx", "dy", "ink", "gaps", "edge")]
        print(f"{pos:9} {xy:8}", *values, item["char"])


if __name__ == "__main__":
    main()
