"""Compare the S3 sample against desktop Mono1, optionally including a UART dump."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import zlib

ROOT = Path(__file__).resolve().parents[2]


def desktop():
    pgm = subprocess.check_output([
        "cargo", "run", "--locked", "--quiet", "-p", "sinopia",
        "--no-default-features", "--", "--profile", "x4-pro", "--embedded-limits",
        "--pixel-format", "mono1", "--frame-budget", "48000", "--font-size", "24",
        "--page", "1", "--output", "-", "examples/the-tide-clock.epub",
    ], cwd=ROOT, env={**os.environ, "SINOPIA_CACHE_DIR": ""})
    header = b"P5\n480 800\n255\n"
    if not pgm.startswith(header):
        raise SystemExit("Unexpected desktop PGM header")
    pixels = pgm[len(header):]
    if len(pixels) != 480 * 800 or set(pixels) != {0, 255}:
        raise SystemExit("Expected a nonblank black-and-white page")
    # Repack independently of the Rust pixel accessor. White is one, MSB first.
    return bytes(sum((v == 255) << (7 - j) for j, v in enumerate(pixels[i:i+8]))
                 for i in range(0, len(pixels), 8))


def compare(name, actual, expected):
    if len(actual) != len(expected):
        raise SystemExit(f"{name} produced {len(actual)} bytes, expected {len(expected)}")
    if actual != expected:
        i = next(i for i, b in enumerate(actual) if b != expected[i])
        raise SystemExit(f"{name} differs on row {i // 60}, byte {i % 60}: "
                         f"{actual[i]:02x} vs desktop {expected[i]:02x}")
    print(f"{name} matches desktop: {len(actual)} bytes, CRC-32 {zlib.crc32(actual):08x}")


def check_log(log, expected):
    crc = zlib.crc32(expected)
    lines = log.splitlines()
    if "SINOPIA FAIL" in log or f"SINOPIA PASS crc32={crc:08x}" not in lines:
        raise SystemExit("Missing successful firmware checksum and PSRAM check")
    if (f"FRAME mono1 width=480 height=800 stride=60 bytes=48000 pool=psram "
            f"crc32={crc:08x} expected={crc:08x}") not in lines:
        raise SystemExit("Unexpected framebuffer layout, location or checksum")
    rows = bytearray()
    for line in lines:
        if line.startswith("ROW "):
            index = len(rows) // 60
            match = re.fullmatch(rf"ROW {index} ([0-9a-f]{{120}})", line)
            if not match:
                raise SystemExit(f"Bad or out-of-order row, expected row {index}")
            rows.extend(bytes.fromhex(match[1]))
    if not rows:
        raise SystemExit("Missing UART rows. Rebuild with --features dump-frame")
    compare("ESP32-S3", rows, expected)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--log", type=Path, help="UART capture from firmware built with dump-frame")
    args = parser.parse_args()
    reference = desktop()
    packed = subprocess.check_output([
        "cargo", "run", "--locked", "--quiet", "-p", "sinopia-esp32", "--example", "packed"
    ], cwd=ROOT)
    compare("Host adapter", packed, reference)
    if args.log:
        check_log(args.log.read_text(errors="replace"), reference)
