"""Prove the baseline comparison catches damage outside dynamic regions."""
import json
import tempfile
import unittest
from pathlib import Path

from PIL import Image

from pixels import check


class PixelTest(unittest.TestCase):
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
