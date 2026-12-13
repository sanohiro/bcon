"""Prove the baseline comparison catches damage outside dynamic regions."""
import json
import tempfile
import unittest
from pathlib import Path

from PIL import Image

from pixels import check
from rotation import compare_pixels


class PixelTest(unittest.TestCase):
    def test_rotation_rounding_is_local_to_the_joined_emoji(self):
        diff = Image.new("RGB", (1024, 768))
        diff.putpixel((13, 80), (1, 0, 1))
        compare_pixels("unicode", diff.copy(), 180)
        with self.assertRaisesRegex(AssertionError, "ime-conversion"):
            compare_pixels("ime-conversion", diff.copy(), 180)
        for point, value in [((13, 80), 2), ((28, 80), 1)]:
            diff.putpixel(point, (value, 0, 0))
            with self.assertRaisesRegex(AssertionError, "unicode"):
                compare_pixels("unicode", diff.copy(), 180)
            diff.putpixel(point, (0, 0, 0))

    def test_candidate_text_has_no_rounding_allowance(self):
        diff = Image.new("RGB", (1024, 768))
        diff.putpixel((129, 171), (0, 0, 1))
        compare_pixels("ime-emoji", diff.copy(), 90)
        diff.putpixel((146, 171), (0, 0, 1))
        with self.assertRaisesRegex(AssertionError, "ime-emoji"):
            compare_pixels("ime-emoji", diff.copy(), 90)

    def test_flag_rounding_stays_inside_each_glyph(self):
        for name in ("ime-flag-page", "ime-flag-selected"):
            diff = Image.new("RGB", (1024, 768))
            diff.putpixel((130, 139), (1, 0, 0))
            compare_pixels(name, diff.copy(), 90)
            for point, value in [((130, 139), 2), ((130, 154), 1), ((146, 139), 1)]:
                damaged = diff.copy()
                damaged.putpixel(point, (value, 0, 0))
                with self.assertRaisesRegex(AssertionError, name):
                    compare_pixels(name, damaged, 90)

    def test_clock_mask_does_not_hide_damage(self):
        with tempfile.TemporaryDirectory() as tmp:
            before, after = (Path(tmp) / name for name in ("before", "after"))
            screen = Image.new("RGB", (1024, 768))
            for run in (before, after):
                path = run / "bcon"
                path.mkdir(parents=True)
                (path / "result.json").write_text(json.dumps({"grid": [100, 37], "layout": [8, 8, 10, 20]}))
                screen.save(path / "lazyvim.png")
            self.assertEqual(check(before, after)["identical"], 1)
            metadata = after / "bcon/result.json"
            original = metadata.read_text()
            metadata.write_text(json.dumps(dict(json.loads(original), virgl_capture=True)))
            with self.assertRaisesRegex(ValueError, "virgl"):
                check(before, after)
            metadata.write_text(original)
            screen.putpixel((970, 740), (255, 255, 255))
            screen.save(after / "bcon/lazyvim.png")
            self.assertEqual(check(before, after)["masked"], 1)
            screen.putpixel((300, 120), (0, 1, 0))
            screen.save(after / "bcon/lazyvim.png")
            self.assertEqual(check(before, after)["failed"], 1)
            (after / "bcon/lazyvim.png").unlink()
            screen.save(after / "bcon/geometry.png")
            self.assertEqual(check(before, after)["failed"], 2)


if __name__ == "__main__":
    unittest.main()
