"""Keep a source byte through a page-boundary reflow and failed reverse reflow.

cargo build --locked -p sinopia --bin sinopia --example simulator
python3 -B tests/conformance/x4_resume.py -v
"""
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest

from simulator import BOOK, ID, PROFILES, TARGET, passage
from touch import replay, tap


# The Tide Clock, chapter 1, paragraph 5. These are normalized UTF-8 bytes,
# including the curly quotes. The selected word is 33 bytes into the paragraph.
WORD = "2:1:439"
PARAGRAPH = "2:1:406"


def desktop(device, size, page):
    """Export by whole-book page, independent of the card and resume path."""
    width, height, *_ = PROFILES[device]
    mono = device == "x4-pro"
    stride = (width + 7) // 8 if mono else width
    env = {k: v for k, v in os.environ.items() if not k.startswith("SINOPIA_")}
    env["SINOPIA_CACHE_DIR"] = ""
    return subprocess.check_output([
        TARGET / "sinopia", "--profile", device, "--embedded-limits",
        "--pixel-format", "mono1" if mono else "gray8", "--frame-budget", str(stride * height),
        "--font-size", str(size), "--page", str(page), "--output", "-", BOOK,
    ], env=env, timeout=30)


def records(state):
    """Include optional staging and backup files, but exclude reading time."""
    return {file.relative_to(state): file.read_bytes()
            for folder in (state, state / "sizes", state / "typography")
            for file in folder.glob(f"{ID}.*")}


class Resume(unittest.TestCase):
    def test_word_crosses_a_page_boundary_only_after_acknowledged_reflow(self):
        self.assertTrue(passage(WORD).startswith("need the other key.”"))
        self.assertTrue(passage(PARAGRAPH).startswith("“I see,” he said. “We’ll need"))
        # At these sizes the word lies on whole-book page 3. One pixel
        # larger moves the entire paragraph to the start of page 4.
        for device, size in (("x4-pro", 27), ("pw6", 65)):
            with self.subTest(device=device), TemporaryDirectory() as directory:
                self.exercise(Path(directory), device, size)

    def exercise(self, root, device, size):
        card = root / "card"
        state = card / "Sinopia"
        position = state / f"{ID}.position"
        legacy = state / "sizes" / f"{ID}.txt"
        typography = state / "typography" / f"{ID}.txt"
        history = state / "statistics" / f"{ID}.txt"
        replay(card, device, [], book=BOOK)
        # Simulate a passage received while offline, with legacy size only.
        position.write_text(WORD)
        legacy.parent.mkdir(exist_ok=True)
        legacy.write_text(str(size))

        width, height, *_ = PROFILES[device]
        x, y, unit = width // 2, height // 2, width // 20
        start = [tap(x, 4 * unit)] if device == "pw6" else []
        aa = tap(x, y)
        larger = tap(x + 4 * unit, y - 4 * unit)
        smaller = tap(x - 4 * unit, y - 4 * unit)
        apply = tap(x, y + 4 * unit)
        cancel = tap(x, y + 6 * unit)

        def run(label, *events, reject=None):
            # Each replay is a fresh process. PW6 presents the shelf first.
            failed = len(start) + reject if reject else None
            frames = replay(card, device, [*start, *events], frames=root / label, fail=failed)
            return frames[len(start):]

        def check_save(anchor, turns):
            self.assertEqual(position.read_bytes(), anchor.encode())
            self.assertEqual(int(legacy.read_text()), size + 1)
            self.assertEqual(typography.read_text().split()[:4], ["1", ID, "serif", str(size + 1)])
            count = int(history.read_text().split()[3], 16) if history.exists() else 0
            self.assertEqual(count, turns)

        opening, menu, draft, moved = run("apply", aa, "swipe:left", larger, apply)
        self.assertTrue(opening.read_bytes() == desktop(device, size, 3), "initial word page")
        self.assertTrue(menu.read_bytes() != opening.read_bytes())
        self.assertTrue(draft.read_bytes() != menu.read_bytes())
        self.assertTrue(moved.read_bytes() == desktop(device, size + 1, 4), "reflowed word page")
        check_save(WORD, 0)
        saved = records(state)

        # Cancel provides an acknowledged reference for every frame up to
        # Apply. Neither the rejected page nor a queued turn may appear.
        before, menu, draft, restored = run("cancel", aa, smaller, cancel)
        self.assertTrue(before.read_bytes() == moved.read_bytes() == restored.read_bytes())
        self.assertTrue(menu.read_bytes() != draft.read_bytes(), "size adjustment must be visible")
        self.assertEqual(records(state), saved)
        visible = run("rejected", aa, smaller, apply, "swipe:left", reject=4)
        self.assertEqual(len(visible), 3)
        for shown, expected in zip(visible, (before, menu, draft)):
            self.assertTrue(shown.read_bytes() == expected.read_bytes(), shown.name)
        self.assertEqual(records(state), saved)
        check_save(WORD, 0)

        # Crossing back and forth deliberately changes the source byte. A
        # reboot at 406 and one at 439 must display the same page at this size.
        resumed, = run("reboot")
        self.assertTrue(resumed.read_bytes() == moved.read_bytes())
        check_save(WORD, 0)
        opened, previous = run("gesture", "swipe:right")
        self.assertTrue(opened.read_bytes() == resumed.read_bytes())
        self.assertTrue(previous.read_bytes() == desktop(device, size + 1, 3), "previous page")
        check_save("2:1:0", 1)
        opened, returned = run("button", "right")
        self.assertTrue(opened.read_bytes() == previous.read_bytes())
        self.assertTrue(returned.read_bytes() == moved.read_bytes())
        check_save(PARAGRAPH, 2)
        reopened, = run("paragraph")
        self.assertTrue(reopened.read_bytes() == resumed.read_bytes())
        check_save(PARAGRAPH, 2)


if __name__ == "__main__":
    unittest.main()
