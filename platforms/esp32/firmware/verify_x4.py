"""Compare one X4 virtual UART boot with a fresh native replay."""
import argparse
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[3]
STAGES = ["start", "swipe", "sleep", "ignored", "wake", "previous", "reject"]


def fields(line):
    return dict(part.split("=", 1) for part in line.split()[1:])


def trace(lines):
    steps = [line for line in lines if line.startswith("X4 ")]
    if [fields(step)["stage"] for step in steps] != STAGES:
        raise SystemExit("Missing, duplicate or out-of-order X4 trace")
    panel = [line for line in lines if line.startswith("PANEL ")]
    if [fields(row)["stage"] for row in panel] != ["row", "timeout", "reader"]:
        raise SystemExit("Missing, duplicate or out-of-order virtual transport probes")
    if [line for line in lines if line.startswith(("PANEL ", "X4 "))] != panel[:2] + steps + panel[2:]:
        raise SystemExit("Expected two panel probes before reading and a summary after it")
    return steps + panel


def verify(log):
    lines = log.read_text(errors="replace").splitlines()
    actual = trace(lines)
    first_crc = fields(actual[0])["crc32"]
    if [line for line in lines if line.startswith("SINOPIA ")] != [
        "SINOPIA esp32s3 psram_bytes=8388608", f"SINOPIA PASS crc32={first_crc}"
    ] or [line for line in lines if line.startswith("FRAME ")] != [
        "FRAME mono1 width=480 height=800 stride=60 bytes=48000 pool=psram "
        f"crc32={first_crc} expected={first_crc}"
    ]:
        raise SystemExit("Expected a single successful X4 boot and a PSRAM-backed portrait frame")

    memory = [fields(line) for line in lines if line.startswith("MEM ")]
    for pool in ("internal", "psram"):
        rows = [row for row in memory if row["pool"] == pool]
        if [row["stage"] for row in rows] != [
            "baseline", "frame", "opened", "layout", *STAGES, "released"
        ]:
            raise SystemExit(f"Incomplete {pool} memory trace")
        baseline = int(rows[0]["free"])
        low = min(int(row["min_free"]) for row in rows)
        stack = min(int(row["stack_min_free"]) for row in rows)
        if min(stack, low) <= 0 or int(rows[-1]["free"]) != baseline:
            raise SystemExit(f"{pool} exhausted or not released")
        print(f"{pool}: peak heap delta {baseline - low} B, minimum unused stack {stack} B")

    host = subprocess.run([
        "cargo", "test", "--locked", "--offline", "-p", "sinopia-esp32",
        "--features", "sdcard", "--test", "x4_diagnostic", "--", "--nocapture",
    ], cwd=ROOT, check=True, text=True, stdout=subprocess.PIPE)
    for expected, observed in zip(trace(host.stdout.splitlines()), actual):
        if observed != expected:
            raise SystemExit(f"Host:   {expected}\nXtensa: {observed}")
    print("X4 host and Xtensa agree on seven reader steps, row failure, BUSY timeout and aborts.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path, help="one qemu.py --x4-pro UART log")
    verify(parser.parse_args().log)
