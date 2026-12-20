"""Check the elapsed-time comparison used in the HTML report."""
import unittest

from unittest.mock import Mock

from compare import (
    check_key_frames, key_stages, image_key_stages, listing_phases, measure_io, memory_kib,
    pooled_latency, scroll_frames, scanout_stats, terminal_counters, timing_gap, touchpad_samples,
)


class MemoryTest(unittest.TestCase):
    def test_media_sample_targets_the_running_bcon(self):
        guest = Mock()
        guest.shell.return_value = "Rss: 1024 kB\n"
        self.assertEqual(memory_kib(guest, pid="123"), {"Rss": 1024})
        command = guest.shell.call_args.args[0]
        self.assertTrue(command.startswith("pid=123\n"))
        self.assertNotIn("terminal.pid", command)

    def test_mapping_counts_stay_separate_from_rollup(self):
        guest = Mock()
        guest.shell.return_value = (
            "Rss: 2048 kB\nPss: 1400 kB\nPrivate_Dirty: 700 kB\n"
            "Mapping: LLVM 1024 400 80\nMapping: Heap 1024 1000 920\nHeap_Rss: 1024 kB\n"
        )
        memory = memory_kib(guest)
        self.assertEqual(memory["Rss"], 2048)
        self.assertEqual(memory["Mapping_LLVM"], {"rss": 1024, "pss": 400, "private": 80})
        self.assertEqual(memory["Mapping_Heap"]["rss"], memory["Heap_Rss"])


class TouchpadTest(unittest.TestCase):
    def test_first_report_is_timed_and_missing_or_reversed_gestures_are_visible(self):
        samples = touchpad_samples(
            [(0, -4), (20_000_000, 4), (40_000_000, -12), (60_000_000, 12)],
            [(1_500_000, 64), (3_000_000, 64), (42_000_000, 65), (60_000_000, 65)],
        )
        self.assertEqual(samples[0], dict(step=-4, reports=2, wrong_direction=0, first_ms=1.5, first_correct_ms=1.5))
        self.assertEqual(samples[1], dict(step=4, reports=0, wrong_direction=0, first_ms=None, first_correct_ms=None))
        self.assertEqual(samples[2]["wrong_direction"], 1)
        self.assertIsNone(samples[2]["first_correct_ms"])
        late = touchpad_samples([(0, 4)], [(1000000, 64), (5000000, 65)])[0]
        self.assertEqual((late["first_ms"], late["first_correct_ms"]), (1, 5))
        self.assertEqual(samples[3], dict(step=12, reports=1, wrong_direction=0, first_ms=0, first_correct_ms=0))


class ScrollFramesTest(unittest.TestCase):
    def test_zero_sequences_and_independent_clocks(self):
        flips, events = scroll_frames(
            "BCON_FRAME_US 200\nBCON_DRM_FLIP 0 5000 199\nBCON_DRM_FLIP 0 5010 200\n"
            "BCON_DRM_FLIP 0 5011 210\nBCON_FRAME_US 210\n", 200, 210)
        self.assertEqual(flips, [200, 210])
        self.assertEqual([event["kms_us"] for event in events], [5010, 5011])

    def test_scanout_uses_refresh_counts_not_number_of_presentations(self):
        # Three flips over 30 refresh cycles, including sequence wrap.
        events = [{"sequence": seq, "kms_us": t, "dispatch_us": t + delay}
                  for seq, t, delay in [(0xfffffff6, 100, 0), (0, 166767, 40000), (20, 500100, 1)]]
        self.assertEqual(scanout_stats(events), {"scroll_scanout_hz": 60, "scroll_flip_p95_ms": 333.333})
        self.assertNotIn("scroll_scanout_hz", scanout_stats(events[:2]))
        for seq in (0, 19):
            events[0]["sequence"] = seq
            self.assertEqual(scanout_stats(events), {"scroll_flip_p95_ms": 333.333})
        events[1]["kms_us"] = 1
        self.assertEqual(scanout_stats(events), {})
        self.assertEqual(scanout_stats([]), {})



class KeyStagesTest(unittest.TestCase):
    def test_image_response_groups_only_complete_sequences(self):
        stages = dict(total_ms=[3, 6, 8, 9], echo_ms=[1, 2, 3, 4], queue_ms=[1, 1])
        result = image_key_stages(stages, [13, 19, 11, 21])
        self.assertEqual(result["echo_ms"], [1, 2, 3, 4])
        self.assertNotIn("queue_ms", result)
        self.assertFalse(image_key_stages(stages, [1, 2, 3]))

    def test_one_visible_change_per_key(self):
        frame = "INFO IME round trip: 480 us\nBCON_FRAME_US 10000\n"
        self.assertEqual(check_key_frames(frame * 101, 100), 101)
        for count in (0, 99, 150, 200):
            with self.assertRaises(RuntimeError):
                check_key_frames(frame * count, 100)

    def test_key_and_ime_samples_are_independent(self):
        stages = key_stages(
            "INFO IME round trip: 521 us\n"
            "INFO latency: focused PTY bytes 92518\n"
            "INFO latency: total 8.4 ms = queue ? + send 0.8 + echo 1.1 + wait 0.1\n"
            "INFO IME round trip: 702 us\n"
        )
        self.assertEqual(stages["ime_ms"], [0.521, 0.702])
        self.assertEqual(stages["total_ms"], [8.4])
        self.assertEqual(stages["send_ms"], [0.8])
        self.assertEqual(stages["pty_bytes"], [92518])
        self.assertNotIn("queue_ms", stages)


class ListingPhasesTest(unittest.TestCase):
    def test_pair_individual_trials_and_include_offset_drift(self):
        phases = listing_phases(
            [(9.999, 10.0), (10.0, 10.001)], [11, 12], [64, 52],
            [{"start_s": 1.002}, {"start_s": 2.001}], [45, 42],
        )
        self.assertEqual(phases["offset_half_range_ms"], 1)
        self.assertEqual(phases["key_to_command_ms"], [2, 1])
        self.assertEqual(phases["command_end_to_screen_ms"], [17, 9])

    def test_reject_invalid_clocks_and_missing_samples(self):
        with self.assertRaises(RuntimeError):
            listing_phases([(1, 0)], [], [], [], [])
        with self.assertRaises(ValueError):
            listing_phases([(0, 0)], [0], [], [], [])


class TerminalCountersTest(unittest.TestCase):
    def test_measure_io_reports_deltas_without_changing_samples(self):
        guest = Mock()
        guest.shell.side_effect = [
            f"syscr: {count}\nvoluntary_ctxt_switches: 4\nnonvoluntary_ctxt_switches: 9"
            for count in (200, 211)
        ]
        result = {}
        self.assertEqual(measure_io(guest, "burst", result, lambda: [4, 7]), [4, 7])
        self.assertEqual(result["burst_counters"], {
            "syscr": 11, "voluntary_ctxt_switches": 0, "nonvoluntary_ctxt_switches": 0,
        })

    def test_separate_process_reads_from_main_thread_switches(self):
        guest = Mock()
        guest.shell.return_value = (
            "rchar: 100000\nsyscr: 421\nsyscw: 500\n"
            "voluntary_ctxt_switches:\t60\nnonvoluntary_ctxt_switches:\t9\n"
        )
        self.assertEqual(terminal_counters(guest), {
            "syscr": 421, "voluntary_ctxt_switches": 60, "nonvoluntary_ctxt_switches": 9,
        })


class TimingGapTest(unittest.TestCase):
    def setUp(self):
        self.results = {
            "bcon": {"listing_ms": 7},
            "kitty": {"listing_ms": 20},
            "foot": {"listing_ms": 10},
        }

    def test_fastest_peer_is_the_denominator(self):
        gap = timing_gap(self.results, "listing_ms", 1)
        self.assertIn("-30.0% vs foot", gap)
        self.results["bcon"]["listing_ms"] = 15
        self.assertIn("+50.0% vs foot", timing_gap(self.results, "listing_ms", 1))

    def test_omit_bad_output_only_for_the_affected_workload(self):
        self.results["foot"]["cases"] = {"burst": "difference"}
        for result in self.results.values():
            result["burst_ms"] = 5
        self.assertFalse(timing_gap(self.results, "burst_ms", 1))
        self.assertIn("-30.0% vs foot", timing_gap(self.results, "listing_ms", 1))

    def test_no_ranking_for_different_scroll_thresholds(self):
        for result in self.results.values():
            result["touchpad_4_median_ms"] = result["listing_ms"]
        self.assertFalse(timing_gap(self.results, "touchpad_4_median_ms", 1))

    def test_no_terminal_ranking_for_separate_pty(self):
        for result in self.results.values():
            result["drain_ms"] = result["listing_ms"]
        self.assertFalse(timing_gap(self.results, "drain_ms", 1))

    def test_omit_incomplete_or_parallel_results(self):
        self.assertFalse(timing_gap(self.results, "listing_ms", 2))
        self.assertFalse(timing_gap({"bcon": self.results["bcon"]}, "listing_ms", 1))
        for invalid in ({}, {"listing_ms": 0}, {"listing_ms": 2, "error": "timeout"}):
            with self.subTest(invalid=invalid):
                self.results["kitty"] = invalid
                self.assertFalse(timing_gap(self.results, "listing_ms", 1))


class PooledLatencyTest(unittest.TestCase):
    def test_pool_raw_keys_across_complete_cycles(self):
        rows = [
            dict(cycles_completed=1, latency_ms=[2] * 100, kittyload_latency_ms=[1] * 100),
            dict(cycles_completed=2, latency_ms=[4] * 100, kittyload_latency_ms=[1] * 90 + [20] * 10),
        ]
        stats = pooled_latency(rows, 2)
        self.assertEqual(stats["latency"]["median_ms"], 3)
        self.assertEqual(stats["kittyload"], dict(samples=200, median_ms=1, p95_ms=1, p99_ms=20))
        self.assertEqual(pooled_latency(rows, 3), {})
        self.assertEqual(pooled_latency(rows[::-1], 2), {})
        rows[0]["kittyload_latency_ms"].pop()
        self.assertNotIn("kittyload", pooled_latency(rows, 2))
