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


def sample(phase, seq, percent, charging="false"):
    gauge = "None" if percent is None else f"Some(({percent}, {charging}))"
    return f"X4 sample phase={phase} seq={seq} battery={gauge} lamp=true light=(30, 50)"


def sequence(n):
    yield BOOT
    yield FULL
    yield sample("start", 0, 91)
    yield report("start", 0)
    for turn in range(1, n + 1):
        refresh, timing, page = step(turn, full=turn % 6 == 0)
        yield refresh
        yield f"{timing} seq={turn} turn=true"
        yield page


def cycle(turn, seq, percent=90):
    return [sample("checkpoint", seq, percent), FULL, "X4 sleep card=closed",
            POWER, FULL, sample("start", 0, percent), report("start", turn)]


class VerifyTrace(unittest.TestCase):
    def test_overlapping_stage_is_inside_waveform_and_optional_on_legacy_logs(self):
        records = []
        for line in sequence(6):
            if line in (FULL, FAST):
                wave = 1600 if line == FULL else 700
                records.append(f"X4 phases on_ms=30 wave_ms={wave} stage_ms=19 off_ms=40")
            records.append(line)
        result = analyze(records)
        self.assertEqual(result["differential"]["ms"]["staging"]["p50"], 19)
        self.assertEqual(result["cleanup"]["ms"]["waveform"]["p50"], 1600)
        self.assertNotIn("staging", analyze(sequence(1))["differential"]["ms"])
        for invalid in ([], [records[-4]] * 2, [records[-4].replace("stage_ms=19", "stage_ms=1800")],
                        [records[-4].replace("on_ms=30", "on_ms=500")]):
            with self.assertRaises(TraceError):
                analyze([*records[:-4], *invalid, *records[-3:]])


    def test_sequenced_run_and_battery_pairs_include_charging_state(self):
        records = [*sequence(50), *cycle(50, 51)]
        for i in range(9):
            records.extend(cycle(50, 1, 90 - i))
        records[-2] = sample("start", 0, 83, "true")
        result = analyze(records, presses=50, min_streak=50, wakes=10, require_battery=True)
        self.assertTrue(result["sequenced_steps"])
        self.assertEqual(result["cleanup"]["count"], 8)
        self.assertEqual(result["battery_resume_pairs"], 10)
        self.assertEqual(result["pairs_with_charging_indicated"], 1)
        self.assertEqual(result["battery"]["start"]["first_pct"], 91)
        self.assertEqual(result["battery"]["start"]["last_pct"], 83)
        self.assertEqual(result["battery"]["checkpoint"]["samples"], 10)
        self.assertEqual(result["light"]["lit_resumes"], 10)

    def test_missing_gauge_is_unknown_and_settings_reads_are_separate(self):
        records = [*sequence(2), "X4 settings battery=Some((64, true))", *cycle(2, 3, None)]
        result = analyze(records, wakes=1)
        self.assertEqual(result["battery_resume_pairs"], 0)
        self.assertEqual(result["battery"]["settings"]["charging_samples"], 1)
        self.assertIsNone(result["battery"]["checkpoint"]["last_pct"])
        for run in (records, turns(2), sequence(1)):
            with self.assertRaisesRegex(TraceError, "battery evidence"):
                analyze(run, require_battery=True)
        with self.assertRaisesRegex(TraceError, "percentage"):
            analyze([*sequence(2), *cycle(2, 3, 101)])

    def test_gaps_duplicates_missing_cleanup_and_failed_turns(self):
        for old, new in (("seq=6", "seq=7"), ("seq=6", "seq=5"),
                         ("turn=true", "turn=false"), (" seq=6 turn=true", "")):
            records = list(sequence(6))
            records[-2] = records[-2].replace(old, new)
            with self.assertRaises(TraceError):
                analyze(records)
        skipped = list(sequence(6))
        skipped[-3] = FAST
        with self.assertRaisesRegex(TraceError, "sixth turn"):
            analyze(skipped)
        for tail in (cycle(5, 7), cycle(5, 6)[1:], cycle(5, 6)[:1], cycle(5, 6)[:3]):
            with self.assertRaises(TraceError):
                analyze([*sequence(5), *tail], wakes=0)

    def test_usb_boot_is_separate_from_a_verified_power_cycle(self):
        usb = "X4 power_wake=false reset=11 wake=0 ext1=0x0"
        records = list(sequence(2))
        records[0] = usb
        result = analyze(records, wakes=0)
        self.assertEqual(result["initial_reset"], "usb")
        self.assertEqual(result["power_resumes"], 0)
        with self.assertRaisesRegex(TraceError, "USB reset"):
            analyze([*records, *cycle(2, 3)[:3], usb])

    def test_save_and_light_errors_never_pass_or_echo_payload(self):
        for error in ("SD position save failed after", "SD typography save failed after",
                      "SD cannot remember selection", "SD stale position",
                      "X4 sleep-blocked", "X4 frontlight apply failed"):
            with self.assertRaises(TraceError) as caught:
                analyze([*sequence(2), error + " private-text", *cycle(2, 3)])
            self.assertNotIn("private-text", str(caught.exception))
        for old, new in (("lamp=true", "lamp=false"), ("30, 50", "30, 51")):
            records = cycle(2, 3)
            records[-2] = records[-2].replace(old, new)
            with self.assertRaises(TraceError):
                analyze([*sequence(2), *records])

    def test_frontlight_shortcut_without_refresh_preserves_passage_and_checkpoint(self):
        records = [line.replace("30, 50", "0, 50") for line in sequence(2)]
        shortcut = report("frontlight", 2)
        off = shortcut.replace("(30, 50)", "(0, 50)")
        result = analyze([*records, shortcut, off, shortcut, *cycle(2, 3)], presses=2, wakes=1)
        for invalid in (shortcut, off.replace("0, 50", "0, 51")):
            with self.assertRaises(TraceError):
                analyze([*records, shortcut, invalid, *cycle(2, 3)])
        self.assertEqual(result["consecutive_button_turns"], 2)
        self.assertEqual(result["light"]["lit_resumes"], 1)
        for invalid in (report("frontlight", 3), shortcut.replace("(30, 50)", "(30, 60)")):
            with self.assertRaisesRegex(TraceError, "frontlight shortcut"):
                analyze([*records, invalid, *cycle(2, 3)])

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

    def test_home_hold_only_suspends_the_page(self):
        check = list(step(1, action="home-hold", full=True))
        check[-1] = check[-1].replace("overlay=false", "overlay=true")
        analyze([*turns(1), *check, *step(1, action="poll", full=True)], presses=1)
        check[-1] = check[-1].replace("byte_offset: 100", "byte_offset: 200")
        with self.assertRaisesRegex(TraceError, "Home hold"):
            analyze([*turns(1), *check])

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
