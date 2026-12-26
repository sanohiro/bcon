"""Synthetic glyph comparisons without a desktop or VM."""

import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

try:
    from PIL import Image
except ImportError:
    Image = None

spec = importlib.util.spec_from_file_location("glyph_diff", Path(__file__).with_name("glyph_diff.py"))
diff = importlib.util.module_from_spec(spec)
spec.loader.exec_module(diff)


class MeasureTests(unittest.TestCase):
    def test_position_and_polarity(self):
        old = [[0, 0, 0], [255, 127, 0]]
        new = [[0, 255, 127], [0, 0, 0]]
        result = diff.difference(old, new, 0)
        self.assertAlmostEqual(result["dx"], 1)
        self.assertEqual(result["dy"], -1)
        self.assertEqual(result["edge"], 0)
        self.assertEqual(result["ink"], 0)
        self.assertAlmostEqual(result["change"], 2 * 382 / 255)
        def invert(image):
            return [[255 - p for p in row] for row in image]
        self.assertEqual(result, diff.difference(invert(old), invert(new), 255))

    def test_separation(self):
        stroke, blank = [255] * 5, [0] * 5
        old = [stroke, blank, stroke]
        result = diff.difference(old, [stroke] * 3, 0)
        self.assertEqual(result["gaps"], -3)
        self.assertEqual(result["ink"], 5)
        self.assertEqual(diff.profile([stroke, blank, blank, blank, stroke])[3], 3 * 255)
        self.assertEqual(diff.profile([[255, 255], [0, 0], [255, 255]])[3], 0)

    def test_edges_and_disappearing_glyph(self):
        old = [[100, 100, 100], [0, 0, 0]]
        new = [[100, 0, 100], [0, 100, 0]]
        self.assertGreater(diff.difference(old, new, 0)["edge"], 0)
        self.assertEqual(diff.difference(old, [[200] * 3, [0] * 3], 0)["edge"], 0)
        missing = diff.difference(old, [[0] * 3] * 2, 0)
        self.assertLess(missing["ink"], 0)
        for key in ["dx", "dy", "edge"]:
            self.assertIsNone(missing[key])

    def test_reject_ambiguous_layout(self):
        for text in ["", "\n", "a\tb", "か\u3099", "x\u200dX"]:
            with self.assertRaises(ValueError):
                diff.layout(text, None)


@unittest.skipIf(Image is None, "requires Pillow")
class ScreenshotTests(unittest.TestCase):
    def test_grid_and_wide_text(self):
        a = Image.new("RGB", (21, 9), "white")
        b = a.copy()
        b.putpixel((11, 2), (0, 0, 0))
        b.putpixel((3, 6), (0, 0, 0))
        total, items = diff.compare(a, b, (1, 1), (4, 4), text="A警B\nひつ")
        self.assertEqual(total, 5)
        self.assertEqual([(i["char"], i["row"], i["col"], i["x"], i["y"]) for i in items],
                         [("警", 1, 2, 5, 1), ("ひ", 2, 1, 1, 5)])
        self.assertEqual(diff.compare(a, a, (1, 1), (4, 4), grid=(4, 2)), (8, []))

    def test_invalid_pair(self):
        a = Image.new("L", (6, 6))
        for b in [a.resize((6, 7)), Image.new("L", a.size, 255), Image.new("RGBA", a.size)]:
            with self.assertRaises(ValueError):
                diff.compare(a, b, (0, 0), (3, 3), grid=(2, 2))
        for size in [(0, 2), (2, -1), (2, 3)]:
            with self.assertRaises(ValueError):
                diff.compare(a, a, (1, 0), (3, 3), grid=size)

    def test_reject_16_bit_png_before_luma_clipping(self):
        with tempfile.TemporaryDirectory() as root:
            a, b = Path(root) / "a.png", Path(root) / "b.png"
            frame = Image.new("I;16", (8, 8), 65535)
            frame.save(a)
            frame.putpixel((4, 4), 16384)
            frame.save(b)
            with Image.open(a) as before, Image.open(b) as after:
                for first in [before, Image.new("L", before.size, 255)]:
                    with self.assertRaisesRegex(ValueError, "8-bit"):
                        diff.compare(first, after, (0, 0), (8, 8), grid=(1, 1))

    def test_ranked_json(self):
        with tempfile.TemporaryDirectory() as root:
            a, b = Path(root) / "a.png", Path(root) / "b.png"
            frame = Image.new("L", (9, 3))
            frame.save(a)
            for x, value in [(0, 120), (3, 250), (6, 80)]:
                frame.putpixel((x, 1), value)
            frame.save(b)
            report = json.loads(subprocess.check_output([
                sys.executable, diff.__file__, a, b, "--text", "AAZ",
                "--cell", "3", "3", "--unique", "--json", "--limit", "0",
            ]))
            self.assertEqual(report["changed"], 3)
            self.assertEqual([i["col"] for i in report["glyphs"]], [2, 3])


if __name__ == "__main__":
    unittest.main()
