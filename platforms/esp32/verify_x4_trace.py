"""Check a saved x4-fast trace from a controlled, single-book reading run.

Example: python3 platforms/esp32/verify_x4_trace.py trial.log --presses 50 --min-streak 50 --wakes 10

Start with the boot refresh and X4 start. Count physical page-key presses
independently, excluding menu actions and attempts past a book boundary.
Compare the number of key turns against the external count. Newer firmware
numbers redraws to flag missing records. Older traces lack that evidence.
The step clock excludes debounce and queue wait. Use --require-battery
to require start and checkpoint samples on every cycle. Charger status alone cannot
establish whether USB is connected. A source label describes the supplied
capture and cannot authenticate hardware. The output omits raw log lines
and book locations.
"""
import argparse
from collections import Counter
from dataclasses import dataclass, replace
import json
from pathlib import Path
import re
import sys

PHASES = re.compile(
    r"phases on_ms=(\d+) wave_ms=(\d+) stage_ms=(\d+) off_ms=(\d+)"
)
REFRESH = re.compile(
    r"refresh ms=(\d+) transfer_ms=(\d+) panel_ms=(\d+) partial=(true|false) sync_ms=(\d+)"
)
STEP = re.compile(
    r"step before_ms=(\d+) after_ms=(\d+) total_ms=(\d+)(?: seq=(\d+) turn=(true|false))?"
)
GAUGE = r"(?:None|Some\(\((\d+), (true|false)\)\))"
SETTINGS = re.compile(r"settings battery=" + GAUGE)
SAMPLE = re.compile(
    r"sample phase=(start|checkpoint) seq=(\d+) battery=" + GAUGE
    + r" lamp=(true|false) light=\((\d+), (\d+)\)"
)
SAVE_FAILURES = (
    "SD position save failed", "SD typography save failed", "SD cannot remember selection",
    "SD selection load failed", "SD progress load failed", "SD stale position",
    "SD size load failed",
)
REPORT = re.compile(
    r"(start|button|touch|home|home-hold|frontlight|settings|poll|sleep-blocked) shelf=(true|false) "
    r"overlay=(true|false) turns=(\d+) size=(\d+) light=\((\d+), (\d+)\) "
    r"anchor=(None|Some\(ReadingPosition \{ chapter: (?:None|Some\(\d+\)), byte_offset: \d+ \}\))"
)
WAKE = re.compile(r"power_wake=(true|false) reset=(\d+) wake=(\d+) ext1=(0x[0-9a-fA-F]+)")
FAILURES = (
    "BUSY timeout", "still BUSY", "SPI ", "sleep cancelled", "card unavailable",
    "SD cleanup failed", "frontlight cleanup failed", "frontlight restore failed",
    "using foreground key polling", "frontlight apply failed", "sleep-blocked ",
)
# Interruptible keys expire after 3 s in daily/input.rs. Wall time in a
# single step that long can lose a queued press, even with the worker.
TARGET_MS = 500
KEY_EXPIRY_MS = 3000
MAX_LINE = 4096


class TraceError(Exception):
    pass


def require(ok, detail):
    if not ok:
        raise TraceError(detail)


def distribution(histogram):
    """Nearest-rank percentiles from integer millisecond frequencies."""
    count = sum(histogram.values())
    result = {"max": max(histogram)}
    cumulative = 0
    for value, n in sorted(histogram.items()):
        cumulative += n
        for p in (50, 95):
            if cumulative * 100 >= count * p:
                result.setdefault(f"p{p}", value)
    return result


class Timings:
    def __init__(self):
        self.fields = {name: Counter() for name in (
            "transfer", "sync", "panel", "display", "before", "after", "step"
        )}
        self.count = self.over_target = self.expiry_risk = self.panel_over_target = 0

    def add(self, refresh, step, phases):
        self.count += 1
        self.over_target += step[2] > TARGET_MS
        self.panel_over_target += refresh[2] > TARGET_MS
        self.expiry_risk += step[2] > KEY_EXPIRY_MS
        values = (*refresh, *step)
        if phases is not None:
            for name in ("power_on", "waveform", "staging", "power_off"):
                self.fields.setdefault(name, Counter())
            values += phases
        for counts, value in zip(self.fields.values(), values, strict=True):
            counts[value] += 1

    def summary(self):
        return {
            "count": self.count, "steps_over_500ms": self.over_target,
            "panel_alone_over_500ms": self.panel_over_target,
            "steps_over_3000ms": self.expiry_risk,
            "ms": {k: distribution(v) for k, v in self.fields.items() if v},
        }


@dataclass(frozen=True)
class Page:
    reading: bool
    turns: int
    size: str
    light: tuple[str, str]
    anchor: str


class Gauge:
    def __init__(self):
        self.first = self.last = None
        self.readings = self.missing = self.charging = 0

    def observe(self, percent, charging):
        if percent is None:
            self.missing += 1
            return
        value = int(percent)
        require(value <= 100, "invalid battery percentage")
        if self.first is None:
            self.first = value
        self.last = value
        self.readings += 1
        self.charging += charging == "true"

    def summary(self):
        return {"samples": self.readings, "missing": self.missing,
                "charging_samples": self.charging, "first_pct": self.first, "last_pct": self.last}


class Run:
    def __init__(self):
        self.page = self.refresh = self.step = self.phases = None
        self.has_phases = None
        self.boot = self.asleep = self.partial = False
        self.buttons = self.touches = self.wakes = self.starts = 0
        self.streak = self.longest = self.since_full = 0
        self.initial_reset = "unknown"
        self.sequenced = None
        self.seq = self.lamp_missing = self.lit_resumes = 0
        self.checkpoint_charging = self.start_charging = None
        self.paired = self.charging_pairs = 0
        self.start_light = self.checkpoint_light = self.turn = None
        self.battery = {phase: Gauge() for phase in ("start", "checkpoint", "settings")}
        self.fast = Timings()
        self.cleanup = Timings()

    def sample(self, phase, seq, percent, charging, lamp, brightness, warmth):
        light = (brightness, warmth)
        require(int(brightness) <= 100 and int(warmth) <= 100, "invalid light level")
        if phase == "start":
            require(self.boot and self.refresh is not None and self.start_light is None
                    and int(seq) == 0, "missing boot or duplicate start sample")
            self.start_light = light
        else:
            require(self.page and self.sequenced and not self.asleep and self.refresh is None
                    and self.checkpoint_light is None, "unexpected checkpoint")
            require(int(seq) == self.seq + 1, "gap before checkpoint")
            require(light == self.page.light, "checkpoint light differs from last report")
            self.checkpoint_light = light
        self.battery[phase].observe(percent, charging)
        if phase == "start":
            self.start_charging = charging
        else:
            self.checkpoint_charging = charging
        self.lamp_missing += lamp == "false"
        require(lamp == "true" or int(brightness) == 0, "requested light unavailable")

    def record(self, action, shelf, overlay, turns, size, brightness, warmth, anchor):
        reading = shelf == overlay == "false" and anchor != "None"
        current = Page(reading, int(turns), size, (brightness, warmth), anchor)
        previous = self.page
        if action == "frontlight":
            require(previous is not None and not self.asleep and self.checkpoint_light is None
                    and previous.light[1] == warmth and 0 <= int(brightness) <= 100
                    and (int(previous.light[0]) == 0) != (int(brightness) == 0)
                    and replace(previous, light=current.light) == current,
                    "frontlight shortcut changed reading state or reported an invalid level")
            if self.refresh is None:
                self.page = current
                return
        require(self.refresh is not None, "missing refresh before state report")
        if action == "start":
            require(not self.partial and self.step is None, "startup needs a full refresh")
            sampled = self.start_light is not None
            if self.sequenced is None:
                self.sequenced = sampled
            require(sampled == self.sequenced, "missing or inconsistent start sample")
            if sampled:
                require(current.light == self.start_light, "start sample light mismatch")
            if previous is not None:
                require(self.asleep and self.boot, "unexpected restart or missing wake cause")
                require(current.reading and current.anchor == previous.anchor
                        and current.turns == previous.turns and current.size == previous.size
                        and current.light == previous.light, "wake changed passage, turns, size or light")
                self.wakes += 1
                self.lit_resumes += sampled and int(brightness) > 0
                # Only count matched endpoints of a verified Power resume.
                # This is not a measurement of current or elapsed sleep.
                if self.start_charging is not None and self.checkpoint_charging is not None:
                    self.paired += 1
                    self.charging_pairs += "true" in (self.start_charging, self.checkpoint_charging)
            self.start_light = self.checkpoint_light = None
            self.start_charging = self.checkpoint_charging = None
            self.seq = 0
            self.starts += 1
            self.asleep = self.boot = False
            self.since_full = self.streak = 0
        else:
            require(previous is not None and not self.asleep and self.step is not None,
                    "missing start or step before input")
            delta = current.turns - previous.turns
            if action == "home-hold":
                require(previous.reading and not reading and delta == 0 and anchor == previous.anchor,
                        "Home hold must suspend the current passage")
            require(self.turn is None or self.turn == (delta == 1),
                    "intended page turn and acknowledged turn disagree")
            if delta == 0:
                require(not self.partial, "partial refresh without a counted turn")
                self.since_full = self.streak = 0
            else:
                require(delta == 1, "turn count skipped or regressed")
                require(action in ("button", "touch") and previous.reading and reading,
                        "turn outside reading")
                require(anchor != previous.anchor, "turn repeated the same passage")
                require(self.partial == (self.since_full < 5),
                        "expected full cleanup on sixth turn" if self.partial
                        else "unexpected full refresh before sixth turn")
                self.since_full = self.since_full + 1 if self.partial else 0
                self.buttons += action == "button"
                self.touches += action == "touch"
                self.streak = self.streak + 1 if action == "button" else 0
                self.longest = max(self.longest, self.streak)
                (self.fast if self.partial else self.cleanup).add(self.refresh, self.step, self.phases)
        require(int(brightness) <= 100 and int(warmth) <= 100, "invalid light level")
        self.page, self.refresh, self.step, self.phases = current, None, None, None

    def feed(self, line):
        require("SINOPIA FAIL" not in line, "firmware reported failure")
        require(not any(error in line for error in SAVE_FAILURES), "SD save or restore failure")
        _, marker, text = line.partition("X4 ")
        if not marker:
            return
        text = text.strip()
        for failure in FAILURES:
            require(not text.startswith(failure), failure.strip())
        if m := WAKE.fullmatch(text):
            require(not self.boot and self.refresh is None and self.phases is None, "restart inside an incomplete event")
            power, reset, cause, mask = m.groups()
            # IDF 5.5.5 ESP_RST_DEEPSLEEP and ESP_SLEEP_WAKEUP_EXT1 on GPIO3.
            verified = (int(reset), int(cause), int(mask, 16)) == (8, 3, 8)
            require((power == "true") == verified, "inconsistent GPIO3 wake indication")
            # ESP_RST_USB is 11. Other reset reasons do not prove a USB event.
            if self.page is not None:
                require(int(reset) != 11, "USB reset interrupted the run")
                require(self.asleep and verified, "unexpected reset or non-Power wake")
            elif verified:
                self.initial_reset = "power"
            else:
                self.initial_reset = "usb" if int(reset) == 11 else "other"
            self.boot = True
        elif m := SAMPLE.fullmatch(text):
            self.sample(*m.groups())
        elif m := SETTINGS.fullmatch(text):
            self.battery["settings"].observe(*m.groups())
        elif m := PHASES.fullmatch(text):
            require(self.refresh is None and self.phases is None, "duplicate or late refresh phases")
            self.phases = tuple(map(int, m.groups()))
        elif m := REFRESH.fullmatch(text):
            if self.has_phases is None:
                self.has_phases = self.phases is not None
            require(self.has_phases == (self.phases is not None), "inconsistent refresh phases")
            require(self.refresh is None, "unpaired refresh or missing input report")
            total, transfer, panel, partial, sync = m.groups()
            total, transfer, panel, sync = map(int, (total, transfer, panel, sync))
            require(total == panel + transfer and 0 < sync <= transfer and panel > 0,
                    "invalid refresh timing or missing plane sync")
            if self.phases is not None:
                on, wave, stage, off = self.phases
                require(0 < on and 0 < off and 0 < wave and stage <= wave
                        and on + wave + off <= panel, "invalid refresh phases")
            self.refresh = transfer, sync, panel, total
            self.partial = partial == "true"
        elif m := STEP.fullmatch(text):
            require(self.refresh is not None and self.step is None, "unpaired or duplicate step")
            require(self.checkpoint_light is None, "input after sleep checkpoint")
            before, after, total = map(int, m.groups()[:3])
            seq, turn = m.groups()[3:]
            require((seq is not None) == self.sequenced, "missing or unexpected sequence number")
            if seq is not None:
                self.seq += 1
                require(int(seq) == self.seq, "gap or duplicate step number")
                self.turn = turn == "true"
            # Timed::present encloses the panel timer and the diagnostic print.
            require(total >= before + after + self.refresh[3], "step shorter than its phases")
            self.step = before, after, total
        elif m := REPORT.fullmatch(text):
            self.record(*m.groups())
        elif text == "sleep card=closed":
            require(self.page is not None and not self.asleep and self.refresh is not None
                    and not self.partial and self.step is None, "missing full sleep screen")
            require(not self.sequenced or self.checkpoint_light is not None,
                    "missing successful checkpoint before sleep")
            self.asleep, self.refresh, self.phases = True, None, None
        elif text.startswith(("sample ", "phases ", "refresh ", "step ", "power_wake=", "sleep ", "start ",
                              "button ", "touch ", "settings ", "poll ", "home ", "frontlight ",
                              "home-hold ", "sleep-blocked ")):
            raise TraceError("malformed firmware record")

    def summary(self, presses, wakes, min_streak, max_p95_ms, require_battery):
        require(not self.boot and self.refresh is None and self.phases is None and
                (self.asleep or self.checkpoint_light is None), "incomplete boot, refresh or sleep")
        if require_battery:
            require(self.sequenced and self.battery["checkpoint"].readings
                    and not self.battery["start"].missing
                    and not self.battery["checkpoint"].missing, "missing battery evidence")
        require(self.starts and (self.buttons or self.touches or self.wakes), "no verified run")
        if presses is not None:
            require(self.buttons == presses, f"expected {presses} key turns, observed {self.buttons}")
        if min_streak is not None:
            require(self.longest >= min_streak,
                    f"expected {min_streak} consecutive key turns, longest was {self.longest}")
        if wakes is not None:
            require(not self.asleep, "missing Power resume after final sleep")
            require(self.wakes == wakes, f"expected {wakes} Power resumes, observed {self.wakes}")
        partial = self.fast.summary()
        if max_p95_ms is not None:
            require(self.fast.count, "no differential steps for latency check")
            value = partial["ms"]["step"]["p95"]
            require(value <= max_p95_ms, f"differential step p95 {value} ms exceeds {max_p95_ms} ms")
        return {
            "initial_reset": self.initial_reset, "sequenced_steps": self.sequenced,
            "battery": {k: v.summary() for k, v in self.battery.items()},
            "battery_resume_pairs": self.paired,
            "pairs_with_charging_indicated": self.charging_pairs,
            "light": {"unavailable_samples": self.lamp_missing,
                      "lit_resumes": self.lit_resumes,
                      "last_brightness": int(self.page.light[0]),
                      "last_warmth": int(self.page.light[1])},
            "button_turns": self.buttons, "touch_turns": self.touches,
            "consecutive_button_turns": self.longest, "power_resumes": self.wakes,
            "ended_asleep": self.asleep, "differential": partial,
            "cleanup": self.cleanup.summary(),
        }


def analyze(lines, *, presses=None, wakes=None, min_streak=None, max_p95_ms=None, require_battery=False):
    run = Run()
    for number, line in enumerate(lines, 1):
        try:
            require(len(line) <= MAX_LINE, "line too long")
            run.feed(line)
        except TraceError as error:
            raise TraceError(f"line {number}: {error}") from None
    return run.summary(presses, wakes, min_streak, max_p95_ms, require_battery)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path, help="saved regular file only")
    parser.add_argument("--presses", type=int, help="independently counted page-key presses")
    parser.add_argument("--min-streak", type=int, help="minimum uninterrupted page-key turns")
    parser.add_argument("--wakes", type=int, help="expected completed Power sleep/wake pairs")
    parser.add_argument("--max-p95-ms", type=int, help="reject slower differential step p95")
    parser.add_argument("--require-battery", action="store_true", help="require sampled run boundaries")
    parser.add_argument("--source", choices=("device", "synthetic"), default="unverified",
                        help="caller-declared origin of the saved trace")
    args = parser.parse_args()
    try:
        require(args.log.is_file(), "expected a saved regular file")
        with args.log.open(encoding="utf-8", errors="replace") as log:
            result = analyze(iter(lambda: log.readline(MAX_LINE + 1), ""), presses=args.presses,
                             wakes=args.wakes, min_streak=args.min_streak, max_p95_ms=args.max_p95_ms,
                             require_battery=args.require_battery)
        result["declared_source"] = args.source
        print(json.dumps(result, indent=2))
    except OSError:
        sys.exit("Cannot read saved trace")
    except TraceError as error:
        sys.exit(f"X4 trace failed: {error}")


if __name__ == "__main__":
    main()
