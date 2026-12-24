"""Run after cargo build --locked -p sinopia --example simulator.

python3 -B platforms/desktop/tests/offline_reader.py -v
"""
from hashlib import sha256
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests/conformance"))
from bookorbit import BROWSE, CATALOG
from simulator import BOOK, ID, passage
from x4_offline import Peer, TURN, configured
from x4_resume import records


SHELF = "tap:240,790"
SECOND = "tap:240,168"
LARGER = "tap:240,400 tap:336,304 tap:240,496"
SMALLER = "tap:240,400 tap:144,304 tap:240,496"


class Unavailable(Peer):
    def respond(self, data, kind="application/json", status=200):
        # Count the connection and check the request as usual, then hang up
        # without sending even a status line. No BookOrbit service is needed.
        self.close_connection = True


class OfflineReader(unittest.TestCase):
    def replay(self, s, name, keys, *, fail=None, extra=()):
        # Each script starts a new simulator with the same card, origin and
        # disposable catalog and sync credentials, including on error paths.
        frames = s.card.parent / name
        args = ["--frames", frames, *extra]
        if fail:
            args.extend(["--fail-frame", str(fail)])
        self.assertEqual(s.run(keys, extra=args, fail=bool(fail)), [])
        self.assertEqual(s.server.connections, 0, name)
        pages = [sha256(p.read_bytes()).digest() for p in sorted(frames.glob("*.pgm"))]
        if fail:
            self.assertEqual(len(pages), fail - 1)
        return pages

    def check_save(self, s):
        self.assertEqual((s.state / "last.id").read_text(), ID)
        self.assertEqual(list(s.state.glob("*.position")), [s.save])
        self.assertEqual(s.save.read_text(), "2:1:0")
        self.assertTrue(passage(s.save.read_text()).startswith("The Green Buoy"))
        self.assertEqual(s.turns(), 1)
        self.assertEqual((s.state / "sizes" / f"{ID}.txt").read_text(), "25")
        settings = (s.state / "typography" / f"{ID}.txt").read_text().split()
        self.assertEqual(settings[:4], ["1", ID, "serif", "25"])

    def test_failed_position_save_and_local_retry_stay_offline(self):
        with configured() as s:
            s.server.RequestHandlerClass = Unavailable
            first, saved = self.replay(s, "turn", TURN)
            self.assertNotEqual(first, saved)
            self.assertEqual(s.save.read_text(), "2:1:0")

            # Block only the FAT staging file. Acknowledging a different
            # page must not trigger cloud fallback or erase the old save.
            blocked = s.save.with_suffix(".new")
            blocked.mkdir()
            self.assertEqual(self.replay(s, "blocked", "left"), [saved, first])
            self.assertEqual(s.save.read_text(), "2:1:0")
            blocked.rmdir()
            self.assertEqual(self.replay(s, "retry", "left"), [saved, first])
            self.assertEqual(s.save.read_text(), "2:0:0")
            self.assertEqual(self.replay(s, "reopen", ""), [first])

    def test_two_books_reflow_rejected_frames_and_restart_stay_offline(self):
        with configured() as s:
            s.server.RequestHandlerClass = Unavailable
            welcome, = self.replay(s, "seed", "", extra=["--book", s.start])
            # The SD shelf uses directory order. Put the sample in row two
            # regardless of how this host enumerates the disposable files.
            books = s.card / "Books"
            (books / "Second.epub").touch()
            first, second = books.iterdir()
            first.write_bytes(s.start.read_bytes())
            second.write_bytes(BOOK.read_bytes())

            choose = f"{SHELF} {SECOND}"
            before, shelf = self.replay(s, "reject-open", f"{choose} {TURN}", fail=3)
            self.assertEqual(before, welcome)
            self.assertNotEqual(shelf, welcome)
            self.assertFalse(s.save.exists())
            self.assertNotEqual((s.state / "last.id").read_text(), ID)

            pages = self.replay(s, "read", f"{choose} {TURN} {LARGER} {choose} {SHELF}")
            opened, library, clock, turned, menu, draft, applied, returned, reopened, final = pages
            self.assertEqual((opened, library), (welcome, shelf))
            self.assertNotEqual(clock, welcome)
            self.assertNotEqual(turned, clock)
            self.assertNotEqual(menu, draft)
            self.assertNotIn(applied, (turned, draft, returned))
            self.assertEqual((reopened, final), (applied, returned))
            self.check_save(s)
            saved = records(s.state)

            # A rejected change and its queued turn must leave both the
            # acknowledged passage and the last applied type settings intact.
            rejected = self.replay(s, "reject-size", f"{SMALLER} {TURN}", fail=4)
            self.assertEqual(rejected[0], applied)
            self.assertEqual(records(s.state), saved)
            self.assertEqual(self.replay(s, "restart", ""), [applied])
            self.check_save(s)

            # Positive control on the very same endpoint. Only an explicit
            # Browse may reach the peer. The dropped request must not retry.
            self.assertEqual(s.run(BROWSE + " select back"), [("GET", CATALOG)])
            self.assertEqual(s.server.connections, 1)
            self.assertEqual(records(s.state), saved)


if __name__ == "__main__":
    unittest.main()
