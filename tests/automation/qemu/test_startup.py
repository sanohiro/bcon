"""Check startup comparisons independently of a VM."""
import unittest

from startup import summarize, validate_frame


class StartupTest(unittest.TestCase):
    def test_pair_order_and_inclusive_quartiles(self):
        result = summarize({"before": [10, 40, 20], "after": [15, 10, 20]})
        self.assertEqual(result["before"], dict(q1_ms=15, median_ms=20, q3_ms=30))
        self.assertEqual(result["pairs"], 3)
        self.assertEqual(result["wins"], 1)
        self.assertEqual(result["reduction_percent"], 25)

    def test_single_pair_and_incomplete_round(self):
        result = summarize({"before": [4], "after": [5]})
        self.assertEqual(result["after"]["q1_ms"], 5)
        self.assertEqual(result["reduction_percent"], -25)
        with self.assertRaises(ValueError):
            summarize({"before": [4], "after": []})

    def test_modeset_carries_rendered_buffer(self):
        validate_frame(dict(initial_swap=1, modeset=2, submitted=3, retired=4))
        frame = dict(modeset_deferred=1, frame_start=2, rendered=3, swap=4, lock=5,
                     initial_commit_start=6, modeset=7, submitted=8, retired=8)
        validate_frame(frame)
        for invalid in (dict(initial_swap=1), dict(flip_event=8), dict(modeset=2)):
            with self.assertRaises(RuntimeError):
                validate_frame(frame | invalid)
        del frame["initial_commit_start"]
        with self.assertRaises(RuntimeError):
            validate_frame(frame)
