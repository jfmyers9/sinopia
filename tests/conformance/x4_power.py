"""Compare the X4 simulator's virtual card and pixels with the pin-free S3 replay.

Supply --uart for the diagnostic and --persistent-log for the two-boot
runner output. Omit both for host-only CI.
"""
import os
import subprocess
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest
from zlib import crc32

from simulator import ID, ROOT, passage
from touch import replay

UART = None
PERSISTENT_LOG = None
TRACE = ["swipe:left", "sleep", "right", "wake", "left", "right"]


def checksums(pgm):
    """Pack logical and rotated pixels independently of the Rust transfer."""
    header = b"P5\n480 800\n255\n"
    if not pgm.startswith(header) or len(pgm) != len(header) + 480 * 800:
        raise ValueError("Expected portrait PGM")
    portrait = bytearray(48_000)
    landscape = bytearray(48_000)
    for i, gray in enumerate(pgm[len(header):]):
        if gray == 255:
            y, x = divmod(i, 480)
            portrait[i // 8] |= 128 >> (x % 8)
            landscape[x * 100 + (799 - y) // 8] |= 1 << (y % 8)
        elif gray:
            raise ValueError("Expected monochrome pixels")
    return f"{crc32(portrait):08x}", f"{crc32(landscape):08x}"


class Power(unittest.TestCase):
    def test_cold_restart_after_reflow(self):
        # The firmware fixture selects this book from a two-book shelf.
        # Compare from the opened page, where both profiles have the same input.
        with TemporaryDirectory() as directory:
            folder = Path(directory)
            card = folder / "card"
            keys = ["right", "tap:450,300", "select", "down", "select"]
            frames = replay(card, "x4-pro", keys, frames=folder / "frames")
            saved = frames[-1].read_bytes()
            resumed, = replay(card, "x4-pro", [], frames=folder / "restart")
            self.assertTrue(saved == resumed.read_bytes())
            state = card / "Sinopia"
            self.assertEqual((state / "last.id").read_text(), ID)
            self.assertEqual((state / f"{ID}.position").read_text(), "2:1:628")
            self.assertEqual((state / f"sizes/{ID}.txt").read_text(), "25")
            self.assertEqual((state / f"statistics/{ID}.txt").read_text().split()[3], "2")
            _, panel = checksums(saved)
            if PERSISTENT_LOG is not None:
                lines = PERSISTENT_LOG.read_text().splitlines()
                self.assertEqual([line for line in lines if line.startswith("PERSIST ")], [
                    f"PERSIST boot={boot} id={ID} chapter=1 byte=628 size=25 turns=2 crc32={panel}"
                    for boot in (1, 2)
                ])
                self.assertIn(f"X4 persistence PASS across two QEMU boots, panel crc32={panel}", lines)

    def compare_trace(self, pages):
        # CI runs the firmware diagnostic natively. A QEMU log substitutes
        # actual Xtensa output without requiring an SDK on the CI worker.
        if UART is None:
            log = subprocess.check_output([
                "cargo", "test", "--locked", "--offline", "-p", "sinopia-esp32",
                "--features", "sdcard", "--test", "x4_diagnostic", "--", "--nocapture",
            ], cwd=ROOT, text=True, timeout=180)
        else:
            log = UART.read_text()
            self.assertEqual([line for line in log.splitlines() if line.startswith("SINOPIA ")],
                             ["SINOPIA esp32s3 psram_bytes=8388608", "SINOPIA PASS crc32=221c2c74"])
        rows = [dict(field.split("=", 1) for field in line.split()[1:])
                for line in log.splitlines() if line.startswith("X4 ")]
        # The final rejected transfer attempted page two. Only the first
        # page is visible, so chapter zero must remain acknowledged.
        expected = [
            ("start", 1, False, 0, 0),
            ("swipe", 2, False, 1, 1),
            ("sleep", 2, True, 1, 1),
            ("ignored", 2, True, 1, 1),
            ("wake", 3, False, 1, 1),
            ("previous", 4, False, 0, 0),
            ("reject", 5, False, 0, 1),
        ]
        self.assertEqual(len(rows), len(expected))
        for row, (name, count, asleep, chapter, image) in zip(rows, expected):
            self.assertEqual(row, dict(
                stage=name, attempts=str(count), sleeping=str(asleep).lower(),
                rejected=str(name == "reject").lower(), chapter=str(chapter), byte="0",
                crc32=pages[image][0], panel_crc32=pages[image][1]))

    def test_rejected_turn_and_restart(self):
        with TemporaryDirectory() as directory:
            folder = Path(directory)
            card = folder / "card"
            frames = replay(card, "x4-pro", TRACE, frames=folder / "frames", fail=5)
            first, second, woke, previous = [p.read_bytes() for p in frames]
            self.assertNotEqual(first, second)
            self.assertTrue(second == woke and first == previous)
            pages = [checksums(first), checksums(second)]
            self.assertEqual(pages[0][0], "221c2c74")
            self.compare_trace(pages)
            resumed, = replay(card, "x4-pro", [], frames=folder / "restart")
            self.assertTrue(resumed.read_bytes() == first)
            state = card / "Sinopia"
            anchor = (state / f"{ID}.position").read_text()
            self.assertEqual(anchor, "2:0:0")
            self.assertTrue(passage(anchor).startswith("The Harbour Bell"))
            self.assertEqual((state / f"statistics/{ID}.txt").read_text().split()[3], "2")

    def test_failed_wake_preserves_last_turn(self):
        with TemporaryDirectory() as directory:
            folder = Path(directory)
            card = folder / "card"
            keys = ["right", "sleep", "tap:10,400", "wake", "left"]
            _, last = replay(card, "x4-pro", keys, frames=folder / "failed", fail=3)
            resumed, = replay(card, "x4-pro", [], frames=folder / "restart")
            self.assertTrue(resumed.read_bytes() == last.read_bytes())
            state = card / "Sinopia"
            self.assertEqual((state / f"{ID}.position").read_text(), "2:1:0")
            self.assertEqual((state / f"statistics/{ID}.txt").read_text().split()[3], "1")

    @unittest.skipUnless(os.getenv("SINOPIA_TEST_WINDOW") == "1", "native display required")
    def test_window(self):
        with TemporaryDirectory() as directory:
            card = Path(directory)
            replay(card, "x4-pro", TRACE[:4], window=True)
            self.assertEqual((card / f"Sinopia/{ID}.position").read_text(), "2:1:0")


if __name__ == "__main__":
    if "--persistent-log" in sys.argv:
        index = sys.argv.index("--persistent-log")
        PERSISTENT_LOG = Path(sys.argv.pop(index + 1))
        sys.argv.pop(index)
    if "--uart" in sys.argv:
        index = sys.argv.index("--uart")
        UART = Path(sys.argv.pop(index + 1))
        sys.argv.pop(index)
    unittest.main()
