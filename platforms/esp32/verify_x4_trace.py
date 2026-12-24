"""Check a saved x4-fast trace from a controlled, single-book reading run.

Example: python3 platforms/esp32/verify_x4_trace.py trial.log --presses 50 --min-streak 50 --wakes 10

Start with the boot refresh and X4 start. Count physical page-key presses
independently, excluding menu actions and attempts past a book boundary.
The firmware logs acknowledged turns, not raw keys. Counts can expose a
shortfall but cannot distinguish a dropped key from a gap in the capture.
The step clock excludes debounce and queue wait. No raw log lines, book
locations or other personal fields are included in the output.
"""
import argparse
from collections import Counter
from dataclasses import dataclass
import json
from pathlib import Path
import re
import sys

REFRESH = re.compile(
    r"refresh ms=(\d+) transfer_ms=(\d+) panel_ms=(\d+) partial=(true|false) sync_ms=(\d+)"
)
STEP = re.compile(r"step before_ms=(\d+) after_ms=(\d+) total_ms=(\d+)")
REPORT = re.compile(
    r"(start|button|touch|home|settings|poll|sleep-blocked) shelf=(true|false) "
    r"overlay=(true|false) turns=(\d+) size=(\d+) light=\((\d+), (\d+)\) "
    r"anchor=(None|Some\(ReadingPosition \{ chapter: (?:None|Some\(\d+\)), byte_offset: \d+ \}\))"
)
WAKE = re.compile(r"power_wake=(true|false) reset=(\d+) wake=(\d+) ext1=(0x[0-9a-fA-F]+)")
FAILURES = (
    "BUSY timeout", "still BUSY", "SPI ", "sleep cancelled", "card unavailable",
    "SD cleanup failed", "frontlight cleanup failed", "frontlight restore failed",
    "using foreground key polling",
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

    def add(self, refresh, step):
        self.count += 1
        self.over_target += step[2] > TARGET_MS
        self.panel_over_target += refresh[2] > TARGET_MS
        self.expiry_risk += step[2] > KEY_EXPIRY_MS
        for counts, value in zip(self.fields.values(), (*refresh, *step), strict=True):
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


class Run:
    def __init__(self):
        self.page = self.refresh = self.step = None
        self.boot = self.asleep = self.partial = False
        self.buttons = self.touches = self.wakes = self.starts = 0
        self.streak = self.longest = self.since_full = 0
        self.fast = Timings()
        self.cleanup = Timings()

    def record(self, action, shelf, overlay, turns, size, brightness, warmth, anchor):
        require(self.refresh is not None, "missing refresh before state report")
        reading = shelf == overlay == "false" and anchor != "None"
        current = Page(reading, int(turns), size, (brightness, warmth), anchor)
        previous = self.page
        if action == "start":
            require(not self.partial and self.step is None, "startup needs a full refresh")
            if previous is not None:
                require(self.asleep and self.boot, "unexpected restart or missing wake cause")
                require(current == previous, "wake changed passage, turns, size or light")
                self.wakes += 1
            self.starts += 1
            self.asleep = self.boot = False
            self.since_full = self.streak = 0
        else:
            require(previous is not None and not self.asleep and self.step is not None,
                    "missing start or step before input")
            delta = current.turns - previous.turns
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
                (self.fast if self.partial else self.cleanup).add(self.refresh, self.step)
        self.page, self.refresh, self.step = current, None, None

    def feed(self, line):
        require("SINOPIA FAIL" not in line, "firmware reported failure")
        _, marker, text = line.partition("X4 ")
        if not marker:
            return
        text = text.strip()
        for failure in FAILURES:
            require(not text.startswith(failure), failure.strip())
        if m := WAKE.fullmatch(text):
            require(not self.boot and self.refresh is None, "restart inside an incomplete event")
            power, reset, cause, mask = m.groups()
            # IDF 5.5.5 ESP_RST_DEEPSLEEP and ESP_SLEEP_WAKEUP_EXT1 on GPIO3.
            verified = (int(reset), int(cause), int(mask, 16)) == (8, 3, 8)
            require((power == "true") == verified, "inconsistent GPIO3 wake indication")
            if self.page is not None:
                require(self.asleep and verified, "unexpected reset or non-Power wake")
            self.boot = True
        elif m := REFRESH.fullmatch(text):
            require(self.refresh is None, "unpaired refresh or missing input report")
            total, transfer, panel, partial, sync = m.groups()
            total, transfer, panel, sync = map(int, (total, transfer, panel, sync))
            require(total == panel + transfer and 0 < sync <= transfer and panel > 0,
                    "invalid refresh timing or missing plane sync")
            self.refresh = transfer, sync, panel, total
            self.partial = partial == "true"
        elif m := STEP.fullmatch(text):
            require(self.refresh is not None and self.step is None, "unpaired or duplicate step")
            before, after, total = map(int, m.groups())
            # Timed::present encloses the panel timer and the diagnostic print.
            require(total >= before + after + self.refresh[3], "step shorter than its phases")
            self.step = before, after, total
        elif m := REPORT.fullmatch(text):
            self.record(*m.groups())
        elif text == "sleep card=closed":
            require(self.page is not None and not self.asleep and self.refresh is not None
                    and not self.partial and self.step is None, "missing full sleep screen")
            self.asleep, self.refresh = True, None
        elif text.startswith(("refresh ", "step ", "power_wake=", "sleep ", "start ",
                              "button ", "touch ", "settings ", "poll ", "home ", "sleep-blocked ")):
            raise TraceError("malformed firmware record")

    def summary(self, presses, wakes, min_streak, max_p95_ms):
        require(not self.boot and self.refresh is None, "incomplete boot, refresh or step")
        require(self.starts and (self.buttons or self.touches or self.wakes), "no verified run")
        if presses is not None:
            require(self.buttons == presses, f"expected {presses} key turns, observed {self.buttons}")
        if min_streak is not None:
            require(self.longest >= min_streak,
                    f"expected {min_streak} consecutive key turns, longest was {self.longest}")
        if wakes is not None:
            require(self.wakes == wakes, f"expected {wakes} Power resumes, observed {self.wakes}")
        partial = self.fast.summary()
        if max_p95_ms is not None:
            require(self.fast.count, "no differential steps for latency check")
            value = partial["ms"]["step"]["p95"]
            require(value <= max_p95_ms, f"differential step p95 {value} ms exceeds {max_p95_ms} ms")
        return {
            "button_turns": self.buttons, "touch_turns": self.touches,
            "consecutive_button_turns": self.longest, "power_resumes": self.wakes,
            "ended_asleep": self.asleep, "differential": partial,
            "cleanup": self.cleanup.summary(),
        }


def analyze(lines, *, presses=None, wakes=None, min_streak=None, max_p95_ms=None):
    run = Run()
    for number, line in enumerate(lines, 1):
        try:
            require(len(line) <= MAX_LINE, "line too long")
            run.feed(line)
        except TraceError as error:
            raise TraceError(f"line {number}: {error}") from None
    return run.summary(presses, wakes, min_streak, max_p95_ms)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path, help="saved regular file only")
    parser.add_argument("--presses", type=int, help="independently counted page-key presses")
    parser.add_argument("--min-streak", type=int, help="minimum uninterrupted page-key turns")
    parser.add_argument("--wakes", type=int, help="expected completed Power sleep/wake pairs")
    parser.add_argument("--max-p95-ms", type=int, help="reject slower differential step p95")
    args = parser.parse_args()
    try:
        require(args.log.is_file(), "expected a saved regular file")
        with args.log.open(encoding="utf-8", errors="replace") as log:
            result = analyze(iter(lambda: log.readline(MAX_LINE + 1), ""), presses=args.presses,
                             wakes=args.wakes, min_streak=args.min_streak, max_p95_ms=args.max_p95_ms)
        print(json.dumps(result, indent=2))
    except OSError:
        sys.exit("Cannot read saved trace")
    except TraceError as error:
        sys.exit(f"X4 trace failed: {error}")


if __name__ == "__main__":
    main()
