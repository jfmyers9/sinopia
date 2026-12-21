"""Replay the filesystem adapters. Set SINOPIA_TEST_WINDOW=1 for native demos."""
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from xml.etree import ElementTree
from zipfile import ZipFile

ROOT = Path(__file__).absolute().parents[2]
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug"
SIM = Path(os.environ.get("SINOPIA_TEST_SIMULATOR", TARGET / "examples/simulator")).absolute()
BOOK = ROOT / "examples/the-tide-clock.epub"
ID = "9ad7e5a436520384"
# Hand-checked positions in the sample's XHTML, independent of the Rust pager.
# The landscape first turn is within a paragraph. The others cross a chapter.
PROFILES = {
    "x4-pro": (480, 800, 24, 1, 0, "The Green Buoy"),
    "waveshare": (800, 480, 24, 0, 519, "been, a narrow road"),
    "pw5": (1236, 1648, 42, 1, 0, "The Green Buoy"),
    "pw6": (1264, 1680, 44, 1, 0, "The Green Buoy"),
}


def passage(record):
    """Independent normalization for this fixture's heading and paragraphs only."""
    version, chapter, offset = map(int, record.split(":"))
    if version != 2:
        raise ValueError("Expected a v2 EPUB position")
    with ZipFile(BOOK) as book:
        section = ElementTree.fromstring(book.read(f"OPS/text/part {chapter + 1}.xhtml"))
    text = "\n\n".join("".join(node.itertext()) for node in section.find("{*}body"))
    return text.encode("utf-8")[offset:].decode("utf-8")


class Simulator(unittest.TestCase):
    def check_position(self, device, record):
        _, _, _, chapter, offset, expected = PROFILES[device]
        self.assertEqual(record, f"2:{chapter}:{offset}")
        self.assertTrue(passage(record).startswith(expected), expected)

    def test_reject_an_incorrect_but_valid_anchor(self):
        with TemporaryDirectory() as folder:
            card = Path(folder)
            command = [SIM, "--root", card, "--script"]
            subprocess.run([*command, "down"], check=True, timeout=15, capture_output=True)
            position = card / "Sinopia" / f"{ID}.position"
            self.check_position("x4-pro", position.read_text())
            # 'Green Buoy' is in the right chapter but drops 'The'.
            position.write_text("2:1:4")
            subprocess.run([*command, ""], check=True, timeout=15, capture_output=True)
            wrong = position.read_text()
            self.assertTrue(passage(wrong).startswith("Green Buoy"))
            with self.assertRaises(AssertionError):
                self.check_position("x4-pro", wrong)

    @unittest.skipUnless(os.environ.get("SINOPIA_TEST_WINDOW") == "1", "requires a window server")
    def test_window(self):
        for device in PROFILES:
            with self.subTest(profile=device), TemporaryDirectory() as folder:
                card = Path(folder)
                kindle = device.startswith("pw")
                command = [SIM, "--device", device, "--root", card, "--delay-ms", "50", "--demo"]
                state = card / "Sinopia"
                for keys in (["select right", "select"] if kindle else ["down", ""]):
                    result = subprocess.run([*command, keys], timeout=20, capture_output=True)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.check_position(device, (state / f"{ID}.position").read_text())
                    fields = (state / f"statistics/{ID}.txt").read_text().split()
                    self.assertEqual(int(fields[3], 16), 1)

    def test_session(self):
        for device in PROFILES:
            with self.subTest(profile=device), TemporaryDirectory() as folder:
                self.exercise(device, Path(folder))

    def exercise(self, device, folder):
        width, height, size, _, _, _ = PROFILES[device]
        kindle = device.startswith("pw")
        card = folder / "virtual card"
        state = card / "Sinopia"
        position = state / f"{ID}.position"
        settings = state / f"sizes/{ID}.txt"
        history = state / f"statistics/{ID}.txt"
        start = "select " if kindle else ""

        def replay(name, keys, fail=None):
            frames = folder / name
            command = [SIM, "--device", device, "--root", card,
                       "--script", start + keys, "--frames", frames]
            if fail:
                command.extend(["--fail-frame", str(fail)])
            result = subprocess.run(command, text=True, capture_output=True, timeout=45)
            if fail:
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(f"Injected display failure at frame {fail}", result.stderr)
            else:
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            files = sorted(frames.glob("*.pgm"))
            header = f"P5\n{width} {height}\n255\n".encode()
            for i, path in enumerate(files, 1):
                self.assertEqual(path.name, f"{i:04}.pgm")
                self.assertEqual(path.stat().st_size, len(header) + width * height)
                with path.open("rb") as stream:
                    self.assertEqual(stream.read(len(header)), header)
            if fail:
                self.assertEqual(len(files), fail - 1)
            return files[1:] if kindle else files  # skip the initial shelf

        def turns():
            version, book, _, count, _, _ = history.read_text().split()
            self.assertEqual((version, book), ("1", ID))
            return int(count, 16)

        # Launch without a script gesture on SD. On Kindle open the sample.
        opening, = replay("open", "")
        self.assertFalse(position.exists())
        subprocess.run([sys.executable, ROOT / "tools/dictionaries/sample.py", state],
                       check=True, timeout=10, capture_output=True)
        page = "right menu right select" if kindle else "down select down select"
        frames = replay("changed", page)
        self.assertEqual(len(frames), 5)
        self.assertEqual(opening.read_bytes(), frames[0].read_bytes())
        self.assertNotEqual(frames[0].read_bytes(), frames[1].read_bytes())
        self.assertNotEqual(frames[1].read_bytes(), frames[-1].read_bytes())
        self.check_position(device, position.read_text())
        self.assertEqual(int(settings.read_text()), size + 1)
        self.assertEqual(turns(), 1)
        resumed = frames[-1].read_bytes()

        # Two source choices must produce different definitions for the same
        # two words. Test before and after another process opens the save.
        if device != "waveshare":
            tools = "up" if kindle else "menu"
            definitions = []
            for index, choose in enumerate(["select", "down select"]):
                keys = f"{tools} down select {choose} select select down down select back"
                visit = replay(f"words{index}", keys)
                self.assertEqual(visit[0].read_bytes(), resumed)
                self.assertEqual(visit[-1].read_bytes(), resumed)
                self.assertEqual(visit[-7].read_bytes(), visit[-5].read_bytes())
                self.assertNotEqual(visit[-5].read_bytes(), visit[-3].read_bytes())
                definitions.append((visit[-6].read_bytes(), visit[-2].read_bytes()))
            for first, second in zip(*definitions):
                self.assertNotEqual(first, second, "expected two distinct dictionary hits")

        # Leave the page, toggle both marks, then reverse them after restart.
        marks = state / f"library/{ID}.txt"
        for actions, flags in [("select menu down select", "11"), ("down select menu select", "00")]:
            visit = replay(f"marks{flags}", f"back menu {actions} select")
            self.assertEqual(visit[-1].read_bytes(), resumed)
            self.assertEqual(marks.read_text().split()[:3], ["1", ID, flags])
            self.assertEqual(turns(), 1)
            self.check_position(device, position.read_text())

        # Reject the next turn, then restart from disk after the rejected update.
        first, = replay("rejected", "right" if kindle else "down", 3 if kindle else 2)
        self.assertEqual(first.read_bytes(), resumed)
        reopened, = replay("restart", "")
        self.assertEqual(reopened.read_bytes(), resumed)
        self.check_position(device, position.read_text())
        self.assertEqual(int(settings.read_text()), size + 1)
        self.assertEqual(turns(), 1)


if __name__ == "__main__":
    unittest.main()
