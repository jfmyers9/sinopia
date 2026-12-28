"""Summarize complete native X4 check/send pairs in a raw serial capture.

Use only for controlled, successful BookOrbit trials on an existing record.
The transport trace cannot prove which passage was sent or accepted.
"""
import argparse
from pathlib import Path
import re

MEM = re.compile(
    rb"MEM stage=sync-(before|released) pool=(internal|psram) "
    rb"free=(\d+) min_free=(\d+) largest=(\d+) stack_min_free=(\d+)"
)
END = re.compile(rb"X4 sync-window ms=(\d+) measured=true")
START = [b"X4 sync station-ready", b"X4 sync clock-ready", b"X4 tailnet started"]
TLS = [b"X4 sync tls-start", b"X4 tunnel tls-ready", b"X4 tunnel request-sent",
       b"X4 sync tls-released", b"X4 tunnel response status=200"]
ACK = b"X4 reading time acknowledged"
STOP = [b"X4 tailnet released", b"X4 sync station-released"]


def windows(stream):
    """Read one bounded window at a time. Never echo capture text."""
    records = []
    stats = {}
    count = 0
    while raw := stream.readline(4097):
        if len(raw) > 4096:
            raise ValueError("Oversized serial line")
        line = raw.strip()
        if match := MEM.fullmatch(line):
            stage, pool, *numbers = match.groups()
            records.append(stage + pool)
            stats[stage, pool] = tuple(map(int, numbers))
        elif line == ACK and count % 2 == 0:
            # A history batch follows the review GET on that connection.
            # Require a complete exchange and the local receipt checkpoint.
            if records[-5:] not in (TLS, TLS[:-1] + [b"X4 tunnel response status=201"]):
                raise ValueError("Missing history exchange")
            records[-5:] = [ACK]
        elif line == ACK or line in START + TLS + STOP or line.startswith(b"X4 tunnel response status="):
            records.append(line)
        elif line.startswith(b"X4 sync-window"):
            exchanges = 1 if count % 2 == 0 else 3
            batches = records.count(ACK)
            if batches > 4 or (batches and count % 2):
                raise ValueError("Unexpected reading time upload")
            expected = ([b"beforeinternal", b"beforepsram"] + START + TLS * exchanges
                        + [ACK] * batches + STOP + [b"releasedinternal", b"releasedpsram"])
            end = END.fullmatch(line)
            if not end or records != expected:
                raise ValueError(f"Incomplete or unexpected sync window {count + 1}")
            free, low, largest, stack = stats[b"released", b"internal"]
            psram, psram_low, _, _ = stats[b"released", b"psram"]
            count += 1
            yield (f"window={count} tls={exchanges + batches} ms={int(end[1])} internal={free} "
                   f"low={low} largest={largest} psram={psram} psram_low={psram_low} "
                   f"stack_low={stack}")
            records.clear()
        if len(records) > 24:
            raise ValueError("Extra sync events")
    if records or not count or count % 2:
        raise ValueError("Expected complete check and send pairs")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    args = parser.parse_args()
    try:
        with args.trace.open("rb") as capture:
            for summary in windows(capture):
                print(summary)
    except ValueError as error:
        parser.error(str(error))
