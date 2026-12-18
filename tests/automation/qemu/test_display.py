"""Exercise the live console checks against deliberately damaged frames."""
from pathlib import Path
import tempfile
import unittest

from PIL import Image

from run import browser_page, check_flip_timeouts, divider, flag_candidates, image_bars, player_frame


class DisplayTest(unittest.TestCase):
    def test_soak_rejects_flip_timeouts_even_after_recovery(self):
        with tempfile.TemporaryDirectory() as folder:
            log = Path(folder) / "bcon.log"
            log.write_text("DRM page flips unavailable, using synchronous modesets\n")
            check_flip_timeouts(log)
            for message in ("DRM page flip completion timed out",
                            "DRM page flip still busy after a timeout",
                            "DRM page flips keep timing out"):
                with self.subTest(message=message):
                    log.write_text(f"WARN bcon::drm::scanout] {message}\nVT acquired\n")
                    with self.assertRaisesRegex(AssertionError, message):
                        check_flip_timeouts(log)

    def test_kitty_native_and_legacy_extents_are_distinct(self):
        for w, h in ((32, 24), (32, 25), (40, 40)):
            image = Image.new("RGB", (128, 128))
            image.paste("red", (8, 8, 8 + w // 2, 8 + h))
            image.paste("blue", (8 + w // 2, 8, 8 + w, 8 + h))
            self.assertEqual(image_bars(image, "kitty"), (w, h) == (32, 24))
            self.assertEqual(image_bars(image, "kitty", kitty_size=(40, 40)), (w, h) == (40, 40))


    def test_scaled_logo_detects_missing_scanline_and_shift(self):
        image = Image.new("RGB", (1024, 768))
        image.paste("red", (8, 8, 108, 108))
        image.paste("blue", (108, 8, 208, 108))
        self.assertTrue(image_bars(image, "fetch-logo"))
        self.assertFalse(image_bars(image.crop((-1, 0, 1023, 768)), "fetch-logo"))
        image.paste("black", (8, 52, 208, 53))
        self.assertFalse(image_bars(image, "fetch-logo"))

    def test_video_detects_stale_margin_and_wrong_frame(self):
        image = Image.new("RGB", (1024, 768))
        image.paste("red", (8, 108, 508, 608))
        image.paste("blue", (508, 108, 1008, 608))
        self.assertTrue(player_frame(image))
        self.assertFalse(player_frame(image, reverse=True))
        image.putpixel((300, 620), (255, 0, 0))
        self.assertFalse(player_frame(image))

    def test_browser_rejects_stale_form(self):
        color = (35, 150, 220)
        image = Image.new("RGB", (1024, 768), color)
        self.assertTrue(browser_page(image, color))
        image.paste("white", (170, 80, 215, 95))
        self.assertFalse(browser_page(image, color))

    def test_one_pixel_divider_break(self):
        image = Image.new("RGB", (1024, 768))
        image.paste("white", (502, 65, 504, 695))
        self.assertTrue(divider(image, 502, 65, 695))
        image.putpixel((502, 620), (0, 0, 0))
        self.assertFalse(divider(image, 502, 65, 695))

    def test_flag_must_appear_in_both_preedit_and_candidates(self):
        image = Image.new("RGB", (400, 280))
        image.paste("blue", (126, 36, 146, 56))
        image.paste("red", (130, 40, 134, 44))
        for x, y in [(78, 8), (126, 84)]:
            image.paste("white", (x, y, x + 20, y + 20))
            image.paste("red", (x + 6, y + 6, x + 14, y + 14))
        self.assertTrue(flag_candidates(image, True))
        self.assertFalse(flag_candidates(image, False))
        image.paste("black", (126, 84, 146, 104))
        self.assertFalse(flag_candidates(image, True))
