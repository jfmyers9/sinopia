"""Replay offline position handoff on disposable X4 and Paperwhite cards.

cargo build --locked --offline -p sinopia --no-default-features --features window --bin sinopia --example simulator
python3 -B platforms/kindle/verify_handoff.py -v
"""
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from verify import ROOT, build_library, records

sys.path.insert(0, str(ROOT / "tests/conformance"))
from simulator import BOOK, ID, passage
from touch import replay, tap
from x4_resume import PARAGRAPH, desktop, records as reader_records


POSITION = Path(f"{ID}.position")
SIZE = Path("sizes") / f"{ID}.txt"
X4 = "x4-pro"
# With zero paragraph gap, chapter 2 byte 406 sits on page 3 at these
# sizes. The next turn reaches a different hand-checked word on each panel.
# Profile, size, page before enlarging by 1 px, returned byte and text.
HANDOFF = [
    ("pw5", 67, 3, 543, "given Nell a key to every door"),
    ("pw6", 66, 2, 581, "tower, including the little iron hatch"),
]


class PaperwhiteCase(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.library = build_library()

    def check_save(self, state, anchor, size, turns):
        self.assertEqual((state / POSITION).read_bytes(), anchor.encode())
        self.assertEqual((state / SIZE).read_text(), str(size))
        settings = (state / "typography" / f"{ID}.txt").read_text().split()
        self.assertEqual(settings[:4], ["1", ID, "serif", str(size)])
        history = state / "statistics" / f"{ID}.txt"
        count = int(history.read_text().split()[3], 16) if history.exists() else 0
        self.assertEqual(count, turns)

    def kindle(self, card, profile, keys, expected):
        # The stdin host reports the acknowledged byte, even for a passage
        # inside a page that would look identical at several other offsets.
        state = card / "Sinopia"
        output = subprocess.check_output(
            [self.library, profile, card / "Books", state],
            input="\n".join(keys.split()), text=True, timeout=20, env={},
        )
        events = [line for line in output.splitlines() if line.startswith(f"{ID} ")]
        self.assertEqual(events, [
            f"{ID} {cause} ReadingPosition {{ chapter: Some(1), byte_offset: {offset} }}"
            for cause, offset in expected
        ])
        return (state / "screen.pgm").read_bytes()


class Handoff(PaperwhiteCase):
    def test_round_trip(self):
        for profile, size, page, offset, words in HANDOFF:
            with self.subTest(profile=profile), TemporaryDirectory() as folder:
                self.exercise(Path(folder), profile, size, page, offset, words)

    def exercise(self, root, profile, size, page, offset, words):
        x4, pw = root / X4, root / profile
        sd, state = x4 / "Sinopia", pw / "Sinopia"
        # Start with real turns on X4. The third reaches the paragraph
        # beginning on page four at 32 px, with an older FAT backup.
        replay(x4, X4, ["select", *(["down"] * 8), "select", "right", "right", "right"], book=BOOK)
        self.check_save(sd, PARAGRAPH, 32, 3)
        self.assertTrue(passage(PARAGRAPH).startswith("“I see,” he said. “We’ll need"))
        self.assertEqual((sd / POSITION).with_suffix(".bak").read_text(), "2:1:0")
        donor = records(sd)

        # Both processes are closed. Only copy the primary position. Give
        # the Paperwhite its own legacy type size near a page boundary.
        replay(pw, profile, [], book=BOOK)
        (state / SIZE).parent.mkdir(exist_ok=True)
        (state / SIZE).write_text(str(size - 1))
        self.assertEqual((x4 / "Books" / BOOK.name).read_bytes(), (pw / "Books" / BOOK.name).read_bytes())
        local = records(state)
        (state / POSITION).write_bytes(donor[POSITION])
        self.assertEqual(records(state), {**local, POSITION: donor[POSITION]})
        before = (state / POSITION).stat().st_mtime_ns
        _, opened, _, _, applied = replay(
            pw, profile, "select menu right select swipe:left right".split(),
            frames=root / "pw-turn-failed", fail=6,
        )
        self.assertTrue(opened.read_bytes() == desktop(profile, size - 1, page))
        self.assertTrue(applied.read_bytes() == desktop(profile, size, 3))
        self.check_save(state, PARAGRAPH, size, 0)
        resumed = self.kindle(pw, profile, "select", [("Open", 406), ("Close", 406)])
        self.assertTrue(resumed == applied.read_bytes())
        self.assertEqual((state / POSITION).stat().st_mtime_ns, before)

        # Retry the turn, then reject a reverse reflow with a queued turn.
        turned = self.kindle(pw, profile, "select right",
                             [("Open", 406), ("Turn", offset), ("Close", offset)])
        returned = f"2:1:{offset}"
        self.assertTrue(turned == desktop(profile, size, 4))
        self.assertTrue(passage(returned).startswith(words))
        self.check_save(state, returned, size, 1)
        saved = reader_records(state)
        _, cold, _, _ = replay(pw, profile, "select menu left select right".split(),
                               frames=root / "pw-reflow-failed", fail=5)
        self.assertTrue(cold.read_bytes() == turned)
        self.assertEqual(reader_records(state), saved)
        self.check_save(state, returned, size, 1)
        self.assertEqual(records(sd), donor)
        pw_records = records(state)

        # An interrupted copy on the virtual SD card must remain invisible.
        # Publish between runs and leave X4's local settings and history alone.
        staged = (sd / POSITION).with_suffix(".new")
        staged.write_bytes((state / POSITION).read_bytes())
        pending = reader_records(sd)
        replay(x4, X4, [])
        self.assertEqual(reader_records(sd), pending)
        self.check_save(sd, PARAGRAPH, 32, 3)
        local = records(sd)
        local[POSITION] = local.pop(staged.relative_to(sd))
        staged.replace(sd / POSITION)
        self.assertEqual(records(sd), local)
        before = (sd / POSITION).stat().st_mtime_ns

        # At 32 px all three offsets share a page. Shrinking to 31 px
        # sends 406 to page three but keeps the returned word on page four.
        opening, = replay(x4, X4, [], frames=root / "x4-before")
        self.assertTrue(opening.read_bytes() == desktop(X4, 32, 4))

        # Open the daily reading menu and Typography, decrease Size, then
        # apply. The first queued turn is frame 6 and must fail before saving.
        daily = "x4-daily"
        _, _, _, _, moved = replay(
            x4, daily, [tap(240, 400), tap(388, 475), tap(240, 224), tap(340, 748), "right", "right"],
            frames=root / "x4-turn-failed", fail=6,
        )
        # A daily override leaves the legacy profile and its settings intact.
        self.check_save(sd, returned, 32, 3)
        override = sd / "appearance" / f"{ID}.txt"
        saved = override.read_bytes()
        version, book, settings, _checksum = saved.decode().split()
        self.assertEqual((version, book), ("2", ID))
        # The size byte follows the 16 hex digits of the face ID.
        self.assertEqual(int(settings[16:18], 16), 31)
        reboot, = replay(x4, daily, [], frames=root / "x4-restart")
        self.assertTrue(reboot.read_bytes() == moved.read_bytes(), "Daily restart changed the page")
        self.check_save(sd, returned, 32, 3)
        self.assertEqual(override.read_bytes(), saved)
        self.assertEqual((sd / POSITION).stat().st_mtime_ns, before)
        # Compare at matching geometry with the independent plain-profile
        # controls. Its own explicit reflow must also preserve the anchor.
        cold, _, _, plain = replay(x4, X4, ["select", "up", "select"],
                                   frames=root / "x4-after")
        self.assertTrue(cold.read_bytes() == opening.read_bytes())
        self.assertTrue(plain.read_bytes() == desktop(X4, 31, 4))
        self.assertEqual(override.read_bytes(), saved)
        self.assertEqual((sd / POSITION).stat().st_mtime_ns, before)
        self.check_save(sd, returned, 31, 3)
        replay(x4, daily, ["right"])
        self.check_save(sd, "2:2:0", 31, 4)
        self.assertEqual((sd / POSITION).with_suffix(".bak").read_text(), returned)
        self.assertEqual(records(state), pw_records)


if __name__ == "__main__":
    unittest.main()
