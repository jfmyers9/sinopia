"""Drive the same mounted daily reader as the board. Use a disposable card."""
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from simulator import ID
from touch import replay, tap


OPEN = tap(240, 96)
MENU = tap(240, 400)
TYPE = tap(240, 276)
LIGHT = tap(240, 508)
SLEEP = tap(128, 628)


class Daily(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.card = self.root / "card"
        self.state = self.card / "Sinopia"

    def capture(self, name, keys):
        return [path.read_bytes() for path in replay(
            self.card, "x4-daily", keys, frames=self.root / name)]

    def test_touch_menu_and_cold_wake(self):
        frames = self.capture("touch", [
            OPEN, "swipe:left", MENU, TYPE, tap(350, 304), tap(240, 496),
            MENU, LIGHT, tap(240, 250), tap(360, 430), tap(350, 560),
            MENU, SLEEP, "right", OPEN, "wake",
        ])
        # Each transition exactly once. No intermediate reader repaint
        # when going straight from the reading menu to another overlay.
        self.assertEqual(len(frames), 15)
        self.assertTrue(frames[3] == frames[7] == frames[12])
        self.assertTrue(frames[6] == frames[11] == frames[14])
        self.assertTrue(frames[6] != frames[2] and frames[13] != frames[6])
        self.assertEqual((self.state / "last.id").read_text(), ID)
        self.assertEqual((self.state / f"{ID}.position").read_text(), "2:1:0")
        self.assertEqual((self.state / f"sizes/{ID}.txt").read_text(), "25")
        self.assertEqual((self.state / "frontlight.txt").read_text(), "v1 50 100\n")
        self.assertTrue(self.capture("restart", [])[0] == frames[-1])
        counts = (self.state / f"statistics/{ID}.txt").read_text().split()
        self.assertEqual(counts[3], "1")

    def test_buttons_match_touch_and_failed_turn_keeps_position(self):
        keys = self.capture("buttons", ["select", "right", "select", "select", "back"])
        touch = self.capture("taps", [MENU, tap(240, 160), OPEN])
        self.assertEqual(len(keys), 6)
        self.assertEqual(len(touch), 4)
        self.assertTrue(keys[2:] == touch)
        self.assertTrue(keys[2] == keys[-1])
        replay(self.card, "x4-daily", ["right"], fail=2)
        self.assertTrue(self.capture("after-rejection", [])[0] == keys[-1])

    def test_sleep_after_rejected_light_save_keeps_reader_available(self):
        visible = self.capture("reader", [OPEN])[-1]
        blocked = self.state / "frontlight.new"
        blocked.mkdir()
        frames = self.capture("save-error", [MENU, LIGHT, tap(240, 250), "sleep", OPEN])
        self.assertEqual(len(frames), 6)
        self.assertTrue(frames[-1] == visible)
        self.assertFalse((self.state / "frontlight.txt").exists())

    @unittest.skipUnless(os.environ.get("SINOPIA_TEST_WINDOW") == "1", "native display required")
    def test_window(self):
        replay(self.card, "x4-daily", [OPEN, "right", MENU, SLEEP, "right", "wake"], window=True)
        self.assertEqual((self.state / f"{ID}.position").read_text(), "2:1:0")


if __name__ == "__main__":
    unittest.main()
