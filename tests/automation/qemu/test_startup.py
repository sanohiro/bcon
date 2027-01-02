"""Check startup comparisons independently of a VM."""
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

from PIL import Image

from startup import exec_to_pty_frame_us, sample, summarize, summarize_launches, validate_frame


class StartupTest(unittest.TestCase):
    def test_missing_echo_keeps_guest_log_and_last_frame(self):
        guest = Mock()
        blank = Image.new("RGB", (64, 32))
        ready = Image.new("RGB", blank.size, (53, 184, 104))
        guest.frame.side_effect = [blank, ready, ready]
        guest.shell.return_value = "BCON_STARTUP_US input 50000"
        args = SimpleNamespace(cache="warm", echo_delay_ms=0)
        with TemporaryDirectory() as tmp:
            with patch("startup.time.perf_counter", side_effect=[0, .1, .1, 6]):
                with self.assertRaisesRegex(TimeoutError, "round 2 .*before"):
                    sample(guest, Path(tmp), args, 2, "before", 1, 100)
            stem = Path(tmp) / "2-before-missing-echo"
            self.assertEqual(stem.with_suffix(".log").read_text(), guest.shell.return_value)
            with Image.open(stem.with_suffix(".png")) as frame:
                self.assertEqual(frame.tobytes(), ready.tobytes())

    def test_optional_worker_draw_precedes_surface_creation(self):
        frame = dict(renderers_ready=1, worker_draw=2, gpu_ready=3,
                     surface_start=4, submitted=5, retired=6)
        validate_frame(frame)
        for invalid in (dict(worker_draw=0), dict(worker_draw=4), dict(surface_start=2)):
            with self.assertRaisesRegex(RuntimeError, "worker draw"):
                validate_frame(frame | invalid)

    def test_pair_order_and_inclusive_quartiles(self):
        result = summarize({"before": [10, 40, 20], "after": [15, 10, 20]})
        self.assertEqual(result["before"], dict(q1_ms=15, median_ms=20, q3_ms=30, under_100_ms=3))
        self.assertEqual(result["pairs"], 3)
        self.assertEqual(result["wins"], 1)
        self.assertEqual(result["reduction_percent"], 25)

    def test_single_pair_and_incomplete_round(self):
        result = summarize({"before": [4], "after": [5]})
        self.assertEqual(result["after"]["q1_ms"], 5)
        self.assertEqual(result["reduction_percent"], -25)
        with self.assertRaises(ValueError):
            summarize({"before": [4], "after": []})

    def test_echo_and_memory_require_complete_pairs(self):
        row = dict(visible_ms=130, rss_kib=1024, echo_ms=20, launch_to_echo_ms=150)
        rows = dict(before=[row, row], after=[row | dict(rss_kib=512, echo_ms=10), row])
        result = summarize_launches(rows)
        self.assertEqual(result["rss"]["after"]["median_kib"], 768)
        self.assertEqual(result["rss"]["reduction_percent"], 25)
        self.assertNotIn("under_100_ms", result["rss"]["before"])
        self.assertEqual(result["echo"]["wins"], 1)
        self.assertEqual(result["launch_to_echo"]["before"]["median_ms"], 150)
        rows["after"][0].pop("echo_ms")
        self.assertNotIn("echo", summarize_launches(rows))

    def test_device_and_font_durations_use_complete_guest_pairs(self):
        inventory = ('N: Name="Power Button"\nH: Handlers=kbd event3 \n\n'
                     'N: Name="Tablet"\nH: Handlers=mouse2 event14 js0 \n')
        before = dict(event14_start=200, event14_open=56200, fonts_start=1, fallback_fonts=2101)
        after = dict(event14_start=300, event14_open=1300, fonts_start=4, fallback_fonts=3004)
        rows = dict(before=[dict(visible_ms=110, startup_us=before)],
                    after=[dict(visible_ms=95, startup_us=after)])
        result = summarize_launches(rows, inventory)
        self.assertEqual(result["device_open"]["event14"]["name"], "Tablet")
        self.assertEqual(result["device_open"]["event14"]["before"]["median_ms"], 56)
        self.assertEqual(result["device_open"]["event14"]["after"]["median_ms"], 1)
        self.assertEqual(result["font_lookup"]["before"]["median_ms"], 2.1)
        self.assertNotIn("event3", result["device_open"])
        after.pop("event14_open")
        self.assertNotIn("event14", summarize_launches(rows, inventory)["device_open"])

    def test_guest_content_requires_pty_before_draw(self):
        frame = dict(frame_start=80000, retired=97000)
        self.assertIsNone(exec_to_pty_frame_us(3000, frame))
        self.assertIsNone(exec_to_pty_frame_us(3000, frame | dict(pty_change=80001)))
        frame["pty_change"] = 80000
        self.assertEqual(exec_to_pty_frame_us(3000, frame), 100000)

    def test_guest_summary_requires_all_pairs(self):
        row = dict(visible_ms=101, startup_us={}, exec_to_pty_frame_us=100000)
        rows = dict(before=[row], after=[row | dict(exec_to_pty_frame_us=99999)])
        result = summarize_launches(rows)
        self.assertEqual(result["after"]["under_100_ms"], 0)
        guest = result["exec_to_pty_frame"]
        self.assertEqual(guest["before"]["under_100_ms"], 0)
        self.assertEqual(guest["after"]["under_100_ms"], 1)
        self.assertEqual(guest["after"]["median_ms"], 99.999)
        rows["after"][0]["exec_to_pty_frame_us"] = None
        result = summarize_launches(rows)
        self.assertNotIn("exec_to_pty_frame", result)
        self.assertEqual(result["pty_frame_counts"], dict(before=1, after=0))

    def test_untraced_launches_only_report_host_times(self):
        rows = dict(before=[dict(visible_ms=100)], after=[dict(visible_ms=99)])
        result = summarize_launches(rows)
        self.assertNotIn("pty_frame_counts", result)
        self.assertNotIn("exec_to_pty_frame", result)
        self.assertEqual(result["before"]["under_100_ms"], 0)
        self.assertEqual(result["after"]["under_100_ms"], 1)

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

    def test_optional_atomic_and_cursor_intervals(self):
        frame = dict(modeset_deferred=1, frame_start=2, rendered=3, swap=4, lock=5,
                     initial_commit_start=6, modeset=10, submitted=14, retired=14,
                     initial_cursor_start=11, initial_cursor_created=12, initial_cursor_done=13)
        validate_frame(frame)
        atomic = dict(modeset_test_start=7, modeset_commit_start=8, modeset_commit_return=9)
        validate_frame(frame | atomic)
        for invalid in (dict(modeset_commit_return=11), dict(initial_cursor_created=10)):
            with self.assertRaises(RuntimeError):
                validate_frame(frame | atomic | invalid)
        with self.assertRaises(RuntimeError):
            validate_frame(frame | dict(modeset_test_start=7))
