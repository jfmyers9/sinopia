"""Check manual BookOrbit recovery with a disposable loopback peer.

cargo build --locked --offline -p sinopia --bin sinopia --example simulator
python3 -B platforms/kindle/verify_bookorbit.py -v
"""
import unittest

from verify_handoff import PaperwhiteCase, SIZE
from bookorbit import AUTH, LOCAL, PULL, REVIEW, Service, trial
from simulator import passage
from x4_resume import WORD, desktop, records


USE_REMOTE = REVIEW + " down select down select"
READS = [("GET", AUTH), ("GET", PULL), ("GET", PULL)]


class ExpiringPeer(Service):
    def respond(self, data, kind="application/json", status=200):
        # Keep the shared peer's credential and document checks. Reject
        # only the final recheck after a valid preview and user confirmation.
        if self.path == PULL and status == 200:
            self.server.positions.append(self.server.save.read_text())
            if len(self.server.positions) == 2:
                return super().respond(b"{}", status=401)
        return super().respond(data, kind, status)


class ManualReview(PaperwhiteCase):
    def test_expired_confirmation_then_retry(self):
        # The same word crosses a page boundary at different sizes.
        for profile, size in [("pw5", 64), ("pw6", 65)]:
            with self.subTest(profile=profile), trial(profile) as session:
                self.exercise(session, size)

    def exercise(self, session, size):
        profile = session.device
        peer = session.server
        peer.RequestHandlerClass = ExpiringPeer
        peer.save = session.save
        peer.positions = []
        # The synthetic KOReader pointer is 25 characters into paragraph
        # five. Leave the percentage deliberately wrong and supply no map.
        peer.remote.update(progress=LOCAL, percentage=0.01)
        remote = peer.remote.copy()
        session.mapping.unlink()
        self.assertEqual(session.run("select right"), [])
        original = "2:1:0"
        self.assertEqual(session.save.read_text(), original)
        legacy = session.state / SIZE
        legacy.parent.mkdir(exist_ok=True)
        legacy.write_text(str(size))
        saved = records(session.state)
        modified = session.save.stat().st_mtime_ns

        failed = session.card.parent / "expired"
        self.assertEqual(session.run(USE_REMOTE + " select", extra=["--frames", failed]), READS)
        self.assertEqual(peer.positions, [original, original])
        self.assertEqual(records(session.state), saved)
        self.assertEqual(session.save.stat().st_mtime_ns, modified)
        self.assertEqual(peer.remote, remote)
        resumed = self.kindle(session.card, profile, "select", [("Open", 0), ("Close", 0)])
        self.assertTrue(sorted(failed.glob("*.pgm"))[-1].read_bytes() == resumed)
        self.assertEqual(session.turns(), 1)

        # Retry in a new process. Keep the confirmed passage and enlarge
        # the type immediately in the reader opened by the review.
        frames = session.card.parent / "retry"
        calls = session.run(USE_REMOTE + " select select menu right select",
                            extra=["--frames", frames])
        self.assertEqual(calls, READS)
        self.assertEqual(peer.positions, [original] * 4)
        self.assertEqual(peer.remote, remote)
        self.assertTrue(passage(WORD).startswith("need the other key.”"))
        self.check_save(session.state, WORD, size + 1, 1)
        opened, _, _, reflowed = sorted(frames.glob("*.pgm"))[-4:]
        self.assertTrue(opened.read_bytes() == desktop(profile, size, 3))
        self.assertTrue(reflowed.read_bytes() == desktop(profile, size + 1, 4))

        # Reopen without networking. Other offsets on this page can look
        # identical, so verify the host's actual source byte as well.
        reboot = self.kindle(session.card, profile, "select", [("Open", 439), ("Close", 439)])
        self.assertTrue(reboot == reflowed.read_bytes())
        self.check_save(session.state, WORD, size + 1, 1)


if __name__ == "__main__":
    unittest.main()
