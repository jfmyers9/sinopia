"""Check manual BookOrbit recovery with a disposable loopback peer.

cargo build --locked --offline -p sinopia --bin sinopia --example simulator
python3 -B platforms/kindle/verify_bookorbit.py -v
"""
from contextlib import contextmanager
import unittest

from verify_handoff import HANDOFF, PaperwhiteCase, SIZE
from verify import records as card_records
from bookorbit import AUTH, CATALOG, LOCAL, PULL, REVIEW, Service, trial
import setup
from simulator import passage
from touch import replay
from x4_daily import LIBRARY, OPEN
from x4_resume import WORD, desktop, records


USE_REMOTE = REVIEW + " down select down select"
READS = [("GET", AUTH), ("GET", PULL), ("GET", PULL)]


class SetupRecovery(PaperwhiteCase):
    def test_independent_setup_and_offline_resume(self):
        # Daily has no network reviewer in the desktop simulator. Open
        # the same card in the X4 Pro setup UI between two Daily boots.
        with trial("x4-pro") as x4:
            first = replay(x4.card, "x4-daily", [LIBRARY, OPEN, "right"],
                           frames=x4.card.parent / "first")[-1]
            self.assertEqual(x4.save.read_text(), "2:1:0")
            with self.configured(x4, setup.ACCOUNTS[:2], CATALOG):
                frozen = card_records(x4.state)
                x4.server.calls.clear()
                for profile, size, _, offset, words in HANDOFF:
                    with self.subTest(profile=profile), trial(profile) as pw:
                        self.check_paperwhite(pw, size, offset, words)
                        self.assertEqual(card_records(x4.state), frozen)
                        self.assertEqual(x4.server.calls, [])
            cold, = replay(x4.card, "x4-daily", [], frames=x4.card.parent / "cold")
            self.assertTrue(cold.read_bytes() == first.read_bytes())
            self.assertEqual(x4.save.read_text(), "2:1:0")
            self.assertEqual(x4.turns(), 1)

    def check_paperwhite(self, pw, size, offset, words):
        # Same EPUB, separate servers and cards. Reach the passage by
        # turning pages without copying any record.
        replay(pw.card, pw.device, [])
        path = pw.state / SIZE
        path.parent.mkdir(exist_ok=True)
        path.write_text(str(size))
        replay(pw.card, pw.device, ["select", "right", "right", "right"])
        self.assertEqual(pw.save.read_text(), f"2:1:{offset}")
        self.assertTrue(passage(pw.save.read_text()).startswith(words))
        # Opening a page can advance reading time.
        def local_records():
            return {p: data for p, data in card_records(pw.state).items()
                    if p.parts[0] != "statistics"}

        local = local_records()
        with self.configured(pw, setup.ACCOUNTS[2:], AUTH):
            page = self.kindle(pw.card, pw.device, "select", [("Open", offset), ("Close", offset)])
            self.assertTrue(page == desktop(pw.device, size, 4))
            self.assertEqual(pw.turns(), 3)
        self.assertEqual(local_records(), local)

    @contextmanager
    def configured(self, session, credentials, route):
        # The shared driver checks the virtual card and both output
        # streams for passwords, account names and derived credentials.
        run = setup.Setup().replay
        origin = session.args[-1]
        pref = session.state / "bookorbit.origin"
        account = "down " if route == AUTH else ""
        saved = records(session.state)
        modified = session.save.stat().st_mtime_ns
        turns = session.turns()

        # Cancel after entering both fields with a session-only origin.
        cancel = setup.START + "select " + account + "select input select input select back"
        self.assertEqual(run(session, cancel, [origin, *credentials]), [])
        self.assertFalse(pref.exists())
        self.assertEqual(records(session.state), saved)

        # Retry and remember only this server. A fresh process must ask
        # for credentials again, even with synthetic launch variables.
        login = setup.REMEMBER + account + setup.LOGIN
        self.assertEqual(run(session, login, [origin, *credentials]), [("GET", route)])
        self.assertFalse(session.server.bad_auth)
        self.assertEqual(pref.read_text(), f"Sinopia BookOrbit v1\n{origin}\n")
        self.assertEqual(records(session.state), saved)
        if route == AUTH:
            self.assertEqual(run(session, REVIEW + " back", ambient=True), [])
        else:
            self.assertEqual(run(session, "connect select back", ambient=True), [("GET", CATALOG)])
            self.assertEqual(session.server.credentials, [False])
        yield
        forget = setup.SETTINGS + "down " * 5 + "select down select"
        self.assertEqual(run(session, forget), [])
        self.assertFalse(pref.exists())
        self.assertEqual(records(session.state), saved)
        self.assertEqual(session.save.stat().st_mtime_ns, modified)
        self.assertEqual(session.turns(), turns)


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
        for profile, size in [("pw5", 75), ("pw6", 77)]:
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
