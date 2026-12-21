#!/usr/bin/env python3
"""Compare headless and Waveshare samples against desktop Mono1 and optional UART dumps."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import zlib

ROOT = Path(__file__).absolute().parents[2]
SCENES = ("Resolution", "Cover", "Page")


def desktop(profile, scene):
    size = "800 480" if profile == "waveshare" else "480 800"
    source = (["--font-size", "24", "--page", "1", "examples/the-tide-clock.epub"]
              if scene == "Page" else ["--card", scene.lower()])
    binary = os.environ.get("SINOPIA_TEST_DESKTOP")
    command = [binary] if binary else [
        "cargo", "run", "--locked", "--quiet", "-p", "sinopia", "--no-default-features", "--",
    ]
    pgm = subprocess.check_output([
        *command, "--profile", profile, "--embedded-limits",
        "--pixel-format", "mono1", "--frame-budget", "48000", "--output", "-", *source,
    ], cwd=ROOT, env={**os.environ, "SINOPIA_CACHE_DIR": ""})
    header = f"P5\n{size}\n255\n".encode()
    if not pgm.startswith(header):
        raise SystemExit("Unexpected desktop PGM header")
    pixels = pgm[len(header):]
    if len(pixels) != 480 * 800 or set(pixels) != {0, 255}:
        raise SystemExit("Expected a nonblank black-and-white page")
    # Repack independently of the Rust pixel accessor. White is one, MSB first.
    return bytes(sum((v == 255) << (7 - j) for j, v in enumerate(pixels[i:i+8]))
                 for i in range(0, len(pixels), 8))


def compare(name, actual, expected, stride):
    if len(actual) != len(expected):
        raise SystemExit(f"{name} produced {len(actual)} bytes, expected {len(expected)}")
    if actual != expected:
        i = next(i for i, b in enumerate(actual) if b != expected[i])
        raise SystemExit(f"{name} differs on row {i // stride}, byte {i % stride}: "
                         f"{actual[i]:02x} vs desktop {expected[i]:02x}")
    print(f"{name} matches desktop: {len(actual)} bytes, CRC-32 {zlib.crc32(actual):08x}")


def check_log(log, profiles):
    lines = log.splitlines()
    if "SINOPIA FAIL" in log:
        raise SystemExit("Firmware reported a failure")
    waveshare = any(line.startswith("SCENE ") for line in lines)
    references = profiles["waveshare" if waveshare else "x4-pro"]
    width, height = (800, 480) if waveshare else (480, 800)
    stride = width // 8
    # Ignore unrelated IDF and memory messages but enforce the order of all
    # frame headers, rows, completed refreshes and the final success marker.
    stream = iter(line for line in lines if line.startswith(
        ("SCENE ", "FRAME ", "ROW ", "DISPLAY ", "SINOPIA PASS ")))

    def expect(line):
        if next(stream, None) != line:
            raise SystemExit(f"Expected UART record {line}")

    for scene, reference in zip(SCENES if waveshare else ("Page",), references):
        if waveshare:
            expect(f"SCENE {scene}")
        crc = zlib.crc32(reference)
        expect(f"FRAME mono1 width={width} height={height} stride={stride} bytes=48000 "
               f"pool=psram crc32={crc:08x} expected={crc:08x}")
        rows = bytearray()
        for index in range(height):
            match = re.fullmatch(rf"ROW {index} ([0-9a-f]{{{stride * 2}}})", next(stream, ""))
            if not match:
                raise SystemExit(f"Bad or missing {scene} row {index}. Check --features dump-frame")
            rows.extend(bytes.fromhex(match[1]))
        compare(f"ESP32-S3 {scene}", rows, reference, stride)
        if waveshare and not next(stream, "").startswith(f"DISPLAY {scene} full "):
            raise SystemExit(f"Missing completed refresh for {scene}")
    expect(f"SINOPIA PASS crc32={crc:08x}")
    if next(stream, None) is not None:
        raise SystemExit("Expected exactly one boot")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--log", type=Path, help="UART capture from firmware built with dump-frame")
    args = parser.parse_args()
    references = {}
    for profile, scenes in [("x4-pro", ("Page",)), ("waveshare", SCENES)]:
        binary = os.environ.get("SINOPIA_TEST_PACKED")
        command = [binary] if binary else [
            "cargo", "run", "--locked", "--quiet", "-p", "sinopia-esp32", "--example", "packed", "--",
        ]
        packed = subprocess.check_output([*command, profile], cwd=ROOT)
        if len(packed) != 48000 * len(scenes):
            raise SystemExit(f"Wrong packed byte count for {profile}")
        references[profile] = []
        for i, scene in enumerate(scenes):
            reference = desktop(profile, scene)
            references[profile].append(reference)
            compare(f"Host {profile} {scene}", packed[i*48000:(i+1)*48000], reference,
                    100 if profile == "waveshare" else 60)
    if args.log:
        log = args.log.read_text(errors="replace")
        check_log(log, references)
