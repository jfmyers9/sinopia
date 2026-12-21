"""Compare native simulated Paperwhite frames with independent desktop exports."""
import os
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[2]
UNPACK = [bytes(255 if byte & (128 >> bit) else 0 for bit in range(8))
          for byte in range(256)]


def cargo(*args):
    return subprocess.check_output(
        ["cargo", "run", "--locked", "--offline", "--quiet", *args],
        cwd=ROOT, env={**os.environ, "SINOPIA_CACHE_DIR": ""},
    )


def expand(frame, width, stride):
    # Mono1 is MSB first. Discard white padding only at the end of each row.
    pixels = bytearray()
    for offset in range(0, len(frame), stride):
        row = b"".join(UNPACK[b] for b in frame[offset:offset + stride])
        if any(p != 255 for p in row[width:]):
            raise SystemExit("Nonwhite Mono1 padding")
        pixels.extend(row[:width])
    return pixels


def verify(profile, width, height, size, fmt):
    stride = width if fmt == "gray8" else (width + 7) // 8
    payload = stride * height
    trace = cargo("--manifest-path", "platforms/kindle/Cargo.toml",
                  "--example", "paperwhite", "--", profile, fmt)
    if len(trace) != 6 * payload:
        raise SystemExit(f"{profile} {fmt} expected six {payload}-byte frames")
    frames = [memoryview(trace)[i:i + payload] for i in range(0, len(trace), payload)]
    first, turn, menu, draft, applied, resumed = frames
    if turn == menu or menu == draft or turn == applied or applied != resumed:
        raise SystemExit(f"{profile} {fmt} unexpected Aa or resume frames")

    # The fixture's first chapter occupies one page at each tested size.
    for name, frame, page, px in [("open", first, 1, size), ("turn", turn, 2, size),
                                  ("apply", applied, 2, size + 1)]:
        pgm = cargo("-p", "sinopia", "--no-default-features", "--",
                    "--profile", profile, "--embedded-limits", "--pixel-format", fmt,
                    "--frame-budget", str(payload), "--font-size", str(px),
                    "--page", str(page), "--output", "-", "examples/the-tide-clock.epub")
        header = f"P5\n{width} {height}\n255\n".encode()
        pixels = pgm[len(header):]
        if not pgm.startswith(header) or len(pixels) != width * height or min(pixels) == 255:
            raise SystemExit(f"Invalid desktop export for {profile} {fmt} {name}")
        actual = frame if fmt == "gray8" else expand(frame, width, stride)
        if actual != pixels:
            offset = next(i for i, p in enumerate(pixels) if actual[i] != p)
            raise SystemExit(f"{profile} {fmt} {name} differs at ({offset % width}, {offset // width})")
    print(f"{profile} {fmt} matches desktop at open, turn, apply and resume ({payload} bytes/frame)")


if __name__ == "__main__":
    for panel in [("pw5", 1236, 1648, 42), ("pw6", 1264, 1680, 44)]:
        for encoding in ("gray8", "mono1"):
            verify(*panel, encoding)
