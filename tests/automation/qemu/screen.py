"""Read known strings directly from the 100x37 virtual display, without a PTY tap."""
from functools import lru_cache


@lru_cache(maxsize=8192)
def mask(data):
    # Ignore underline and cell margins. Normalize contrast for reverse video,
    # dark themes and syntax colors. Cache repeated glyphs and blank cells.
    bg = data[0]
    # The crest of LazyVim's spelling undercurl reaches row 17 of 20.
    contrast = [abs(value - bg) for value in data[20:170]]
    peak = max(contrast)
    if peak < 22:
        return 0
    threshold = peak * 0.48
    return int.from_bytes(bytes(v >= threshold for v in contrast), "big")


def cell(image, x, y):
    left, top = 8 + 10*x, 8 + 20*y
    return mask(image.crop((left, top, left + 10, top + 20)).tobytes())


class Font:
    def __init__(self, alphabet):
        im = alphabet.convert("L")
        self.shapes = {chr(i+33): [cell(im, i, y) for y in (0, 1)] for i in range(94)}
        self.japanese = [cell(im, i, 2) for i in range(6)]
        self.kana = [cell(im, i, 2) for i in range(6, 14)]
        if len({v[0] for v in self.shapes.values()}) < 85 or len(set(self.japanese + self.kana) - {0}) < 14:
            raise AssertionError("Check the calibration frame, font and grid geometry")

    def plain_prefix(self, image, word, row):
        # Fixed, unstyled fixtures can compare calibrated masks exactly.
        # A fuzzy match can accept row38 while waiting for row39.
        im = image.convert("L")
        return all(cell(im, x, row) == self.shapes[c][0] for x, c in enumerate(word))

    def digit_at(self, im, col, row):
        # A colored background can move the edge of a digit's mask.
        shape = cell(im, col, row)
        distance, digit = min(((shape ^ self.shapes[c][0]).bit_count(), c) for c in "0123456789")
        return digit if distance <= 14 else None

    def numbered_rows(self, image, first, rows=37):
        # Similar digits can both pass the fuzzy word matcher. Require the
        # expected digit to be the closest match in every column and row.
        im = image.convert("L")
        for row in range(rows):
            for col, expected in enumerate(f"{first + row:05d}"):
                if self.digit_at(im, col, row) != expected:
                    return False
        return True

    def find(self, image, word, rows=range(37)):
        im = image.convert("L")
        if word in ("日本語", "にほんご"):
            # Score both halves of a wide glyph together. Antialiasing in
            # reverse video can shift a thin stroke by a pixel in one half.
            refs = self.japanese if word == "日本語" else self.kana
            for y in rows:
                row = [cell(im, x, y) for x in range(100)]
                for x in range(101 - len(refs)):
                    if all(row[x+i] and row[x+i+1] and
                           sum((row[x+j] ^ refs[j]).bit_count() for j in (i, i+1))
                           <= .52 * (refs[i].bit_count() + refs[i+1].bit_count())
                           for i in range(0, len(refs), 2)):
                        return x, y
            return None
        else:
            shapes = [self.shapes[ch] for ch in word]
        for y in rows:
            row = [cell(im, x, y) for x in range(100)]
            for x in range(101 - len(shapes)):
                for i, options in enumerate(shapes):
                    part = row[x+i]
                    if not part or not any((part ^ ref).bit_count() <= max(3, ref.bit_count() * .52)
                                           for ref in options if ref):
                        break
                else:
                    return x, y
        return None


def geometry(image):
    # The guest uses 10x20 cells with two-pixel lines and an 8px margin.
    # Check the entire stroke including the points where four cells meet.
    gray = image.convert("L")
    for y in (17, 57, 97):
        if gray.crop((13, y, 113, y+2)).getextrema()[0] < 100:
            return False
    for x in (12, 62, 112):
        if gray.crop((x, 18, x+2, 98)).getextrema()[0] < 100:
            return False
    for x in (14, 64):
        for y in (19, 59):
            if gray.crop((x, y, x+48, y+38)).getextrema()[1] > 40:
                return False
    for index, pattern in enumerate(("1111", "1111", "1100", "1100", "0011", "0011", "1010", "0101")):
        for quadrant, filled in enumerate(pattern):
            x = 8 + index*10 + quadrant%2*5
            y = 108 + quadrant//2*10
            low, high = gray.crop((x, y, x+5, y+10)).getextrema()
            if (filled == "1" and low < 100) or (filled == "0" and high > 40):
                return False
    return True


def bars(image, reverse=False, large=False, minimum=1000):
    # Require two dense, adjacent rectangles of equal size in the expected order.
    from PIL import ImageChops
    r, g, b = image.split()
    bounds = []
    for primary, other in ((b, r), (r, b)) if reverse else ((r, b), (b, r)):
        region = ImageChops.subtract(primary, ImageChops.lighter(other, g)).point(
            lambda value: 255 if value > 205 else 0)
        box = region.getbbox()
        if not box:
            return False
        x, y, right, bottom = box
        area = (right-x)*(bottom-y)
        if area < (100000 if large else minimum) or region.histogram()[255] < area * .95:
            return False
        bounds.append(box)
    (x, y, a, h), (left, top, end, bottom) = bounds
    if max(abs(top-y), abs(bottom-h), abs((a-x)-(end-left))) > 4 or abs(a-left) > (16 if large else 4):
        return False
    # Scaling blends red and blue at the seam. A black gap is a rendering error.
    return not large or ImageChops.add(r, b).crop((x, y, end, h)).getextrema()[0] > 165


def video(path):
    # Small uncompressed BT.601 YUV420 video, alternating red/blue halves.
    with path.open("wb") as output:
        output.write(b"YUV4MPEG2 W160 H80 F2:1 Ip A1:1 C420jpeg\n")
        for i in range(12):
            output.write(b"FRAME\n")
            for red, blue, size in ((81, 41, 80), (90, 240, 40), (240, 110, 40)):
                row = bytes([red])*size + bytes([blue])*size
                output.write((row[::-1] if i % 2 else row)*size)


def icons(image):
    # Distinct picture and Python icons before eza's two file names.
    # A pair of identical missing-glyph boxes must fail.
    gray = image.convert("L")
    picture, python = (cell(gray, x, 0) for x in (0, 14))
    return min(picture.bit_count(), python.bit_count()) >= 45 and (picture ^ python).bit_count() > 30


def gallery(directory):
    from html import escape
    frames = sorted(directory.glob("*.png"), key=lambda f: f.stat().st_mtime_ns)
    body = ['<!doctype html><meta charset="utf-8"><title>bcon display checks</title>',
            '<style>body{background:#181a1f;color:#eee;font:16px monospace}'
            'img{display:block;margin:10px 0 30px;max-width:100%}a{color:#9ef}</style>',
            '<h1>bcon display checks</h1><a href="result.json">Test results</a>']
    for path in frames:
        if path.stem.endswith("-after"):
            continue
        name = escape(path.name)
        body.append(f'<h2>{escape(path.stem)}</h2><a href="{name}"><img loading="lazy" src="{name}"></a>')
    (directory / "index.html").write_text("\n".join(body))
