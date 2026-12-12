"""Check the displayed frame reader against known encoded frames."""
import tempfile
import unittest
from pathlib import Path

from PIL import Image

from playback import HD, clip, complete_playback, decode, detect_pulses, metrics, sample_ppm, valid_audio


class PlaybackTest(unittest.TestCase):
    def test_counter_at_native_and_scaled_sizes(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "motion.y4m"
            clip(path, 60)
            with path.open("rb") as stream:
                stream.readline()
                for n in range(-30, 270):
                    self.assertEqual(stream.readline(), b"FRAME\n")
                    y = stream.read(640 * 360)
                    stream.seek(640 * 180, 1)
                    if n not in (-1, 0, 1, 42, 128, 239, 240):
                        continue
                    source = Image.frombytes("L", (640, 360), y)
                    for width, height, x, y0 in [(640, 360, 8, 8), (1000, 562, 8, 68)]:
                        screen = Image.new("RGB", (1024, 768))
                        screen.paste(source.resize((width, height)), (x, y0))
                        self.assertEqual(decode(screen), (n if 0 <= n < 240 else 255, width))
                        # A corrupt bit without its matching inverse must fail.
                        start = x + width * 3 // 20
                        color = 255 - screen.getpixel((start + 3, y0 + height // 2))[0]
                        screen.paste((color,) * 3, (start, y0, start + width // 20, y0 + height))
                        self.assertIsNone(decode(screen))

    def test_native_hd_stripes(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "motion.y4m"
            for width, height in set(HD.values()):
                clip(path, 2, width, height)
                with path.open("rb") as stream:
                    self.assertIn(f"W{width} H{height}".encode(), stream.readline())
                    for n in (255, *range(8), 255):
                        self.assertEqual(stream.readline(), b"FRAME\n")
                        source = Image.frombytes("L", (width, height), stream.read(width * height))
                        stream.seek(width * height // 2, 1)
                        screen = Image.new("RGB", (2048, 1152))
                        screen.paste(source, (8, 8))
                        self.assertEqual(decode(screen), (n, width))
                        ppm = Path(tmp) / "screen.ppm"
                        screen.save(ppm)
                        self.assertEqual(sample_ppm(ppm), ((n, width), False))
                    self.assertEqual(stream.read(), b"")

    def test_ready_marker_and_ppm_fallback(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "frame.ppm"
            screen = Image.new("RGB", (1024, 768))
            screen.putpixel((45, 15), (53, 184, 104))
            screen.save(path)
            self.assertEqual(sample_ppm(path), (None, True))
            path.write_bytes(path.read_bytes().replace(b"P6\n", b"P6\n# comment\n", 1))
            self.assertEqual(sample_ppm(path), (None, True))

    def test_playback_needs_all_counters_in_order_and_on_time(self):
        frames = [(i, i * 1000 / 60) for i in range(240)]

        def complete(events, errors=0, drops=0):
            result = metrics("shm60", events, [], 1000, 5)
            result.update(kitty_errors=errors, status=0,
                          mpv={"frame-drop-count": drops, "decoder-frame-drop-count": 0})
            return complete_playback("shm60", result)

        self.assertTrue(complete(frames))
        self.assertFalse(complete(frames[:-1]))
        self.assertFalse(complete(frames[::-1]))
        self.assertFalse(complete([(i, t * 1.2) for i, t in frames]))
        self.assertFalse(complete(frames, errors=1))
        self.assertFalse(complete(frames, drops=1))

    def test_stereo_pulses_and_av_offset(self):
        for left, right in [(1, 1), (1, 0), (0, 1), (0, 0)]:
            channels = ([], [])
            sample = b"\x00\x40"
            silence = b"\x00\x00"
            pcm = (sample if left else silence) + (sample if right else silence)
            chunk = pcm * 480 + bytes(4 * (48000 - 480))
            count = 0
            for second in range(4):
                count = detect_pulses(channels, chunk, count, second + 1)
            result = dict(audio_pulses=channels[0], audio_pulses_right=channels[1],
                          audio_minus_video_ms=[50, -50, 0, 15])
            self.assertEqual(valid_audio(result), bool(left and right))
            if left and right:
                for offset in [None, 50.01, -50.01]:
                    result["audio_minus_video_ms"][0] = offset
                    self.assertFalse(valid_audio(result))
                    self.assertFalse(complete_playback("hda60", result))
                result["audio_minus_video_ms"][0] = 0
                channels[1][0] = (1, 0)
                self.assertFalse(valid_audio(result))
                channels[0][0] = channels[1][0] = (481, 0)
                self.assertFalse(valid_audio(result))

    def test_empty_display(self):
        for color in ("black", "white"):
            self.assertIsNone(decode(Image.new("RGB", (1024, 768), color)))


if __name__ == "__main__":
    unittest.main()
