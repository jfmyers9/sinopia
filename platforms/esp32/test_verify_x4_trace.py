"""Synthetic logs only. Run with python3 platforms/esp32/test_verify_x4_trace.py."""
import json
import unittest

from verify_x4_trace import TraceError, analyze

BOOT = "X4 power_wake=false reset=1 wake=0 ext1=0x0"
POWER = "X4 power_wake=true reset=8 wake=3 ext1=0x8"
FULL = "X4 refresh ms=2063 transfer_ms=354 panel_ms=1709 partial=false sync_ms=120"
FAST = "X4 refresh ms=1042 transfer_ms=264 panel_ms=778 partial=true sync_ms=131"


def report(action, turn):
    return (f"X4 {action} shelf=false overlay=false turns={turn} size=24 light=(30, 50) "
            f"anchor=Some(ReadingPosition {{ chapter: Some(1), byte_offset: {turn * 100} }})")


def step(turn, *, full=False, action="button", after=60):
    yield FULL if full else FAST
    total = 40 + (2063 if full else 1042) + after
    yield f"X4 step before_ms=40 after_ms={after} total_ms={total}"
    yield report(action, turn)


def turns(n):
    yield BOOT
    yield FULL
    yield "X4 daily ready touch=true light=true entries=1 open_ms=2400"
    yield report("start", 0)
    for i in range(1, n + 1):
        yield from step(i, full=i % 6 == 0)


def resume(turn):
    return [FULL, "X4 sleep card=closed", POWER, FULL, report("start", turn)]


class VerifyTrace(unittest.TestCase):
    def test_fifty_turns_with_ten_sleep_cycles(self):
        result = analyze([*turns(50), *resume(50) * 10], presses=50, min_streak=50, wakes=10)
        self.assertEqual(result["power_resumes"], 10)
        self.assertEqual(result["consecutive_button_turns"], 50)
        self.assertEqual(result["differential"]["count"], 42)
        self.assertEqual(result["cleanup"]["count"], 8)
        self.assertEqual(result["differential"]["ms"]["step"]["p95"], 1142)
        self.assertEqual(result["cleanup"]["ms"]["transfer"]["max"], 354)
        self.assertEqual(result["differential"]["steps_over_500ms"], 42)
        self.assertEqual(result["differential"]["panel_alone_over_500ms"], 42)
        self.assertNotIn("anchor", json.dumps(result))

    def test_long_run_tracks_slow_tail_and_queue_expiry_risk(self):
        def run():
            yield from turns(0)
            for turn in range(1, 6001):
                yield from step(turn, full=turn % 6 == 0,
                                after=2500 if turn % 6 == 1 else 60)
        result = analyze(run(), presses=6000)
        fast = result["differential"]
        self.assertEqual(fast["steps_over_3000ms"], 1000)
        self.assertEqual(fast["ms"]["step"], {"p50": 1142, "p95": 3582, "max": 3582})
        with self.assertRaisesRegex(TraceError, "p95"):
            analyze(run(), max_p95_ms=1200)

    def test_missing_or_extra_keys_and_counter_jumps(self):
        for expected in (49, 51):
            with self.assertRaisesRegex(TraceError, "observed 50"):
                analyze(turns(50), presses=expected)
        with self.assertRaisesRegex(TraceError, "skipped"):
            analyze([*turns(1), *step(3)])
        same = list(turns(1))
        same[-1] = same[-1].replace("offset: 100", "offset: 0")
        with self.assertRaisesRegex(TraceError, "same passage"):
            analyze(same)

    def test_overlay_and_resume_reset_cadence(self):
        result = analyze([*turns(5), *step(5, action="settings", full=True),
                          *step(5, action="settings", full=True),
                          *step(6, action="touch"), *resume(6), *step(7)], presses=6)
        self.assertEqual(result["touch_turns"], 1)
        self.assertEqual(result["cleanup"]["count"], 0)
        self.assertEqual(result["consecutive_button_turns"], 5)
        with self.assertRaisesRegex(TraceError, "consecutive"):
            analyze([*turns(5), *resume(5), *step(6)], presses=6, min_streak=6)

    def test_wrong_cadence_or_nonturn_partial(self):
        for event in (step(6), step(5, action="settings")):
            with self.assertRaises(TraceError):
                analyze([*turns(5), *event])
        with self.assertRaisesRegex(TraceError, "unexpected full"):
            analyze([*turns(1), *step(2, full=True)])

    def test_incomplete_refresh_bad_phases_and_cleanup_fail_closed(self):
        for bad in (
            [FULL], [FULL, "X4 step before_ms=1 after_ms=1 total_ms=3"],
            [FULL.replace("354", "355")], [FULL.replace("120", "0")],
            ["X4 BUSY timeout at refresh completion, limit_ms=30000"],
            ["X4 still BUSY, power-off unconfirmed"], ["X4 SPI still pending, retaining bus"],
            ["X4 SD cleanup failed: hidden-message"],
            ["X4 using foreground key polling"], ["SINOPIA FAIL hidden-message"],
            ["X4 button shelf=true"], [FULL, FULL], ["x" * 4097],
        ):
            with self.assertRaises(TraceError) as caught:
                analyze([*turns(5), *bad])
            self.assertNotIn("hidden-message", str(caught.exception))

    def test_only_confirmed_power_resumes_count_and_restore_state(self):
        for replacement in (BOOT, POWER.replace("0x8", "0x18"), POWER.replace("wake=3", "wake=0"),
                            POWER.replace("reset=8", "reset=1"), "X4 sleep cancelled: held"):
            records = resume(2)
            records[2] = replacement
            with self.assertRaises(TraceError):
                analyze([*turns(2), *records])
        for field in ("size=24", "turns=2", "offset: 200", "30, 50"):
            records = resume(2)
            records[-1] = records[-1].replace(field, field + "1")
            with self.assertRaisesRegex(TraceError, "wake changed"):
                analyze([*turns(2), *records])
        with self.assertRaisesRegex(TraceError, "expected 10"):
            analyze([*turns(2), *resume(2) * 9], wakes=10)


if __name__ == "__main__":
    unittest.main()
