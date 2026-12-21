"""Opt-in BookOrbit reading with disposable logins and no passage map.

Build the default simulator, then run python3 -B tests/conformance/autosync.py -v.
The loopback fixture uses synthetic Tide Clock XPointers, not a live KOReader.
"""
from contextlib import contextmanager
import unittest

from bookorbit import AUTH, DIGEST, PULL, PUSH, REMOTE, Service, trial
import setup
from simulator import BOOK, PROFILES, passage

# The non-linear nav document is fragment 1. In fragment 3, character 36
# of the opening paragraph follows curly quotes and is chapter byte 58.
START = "2:1:58"
INCOMING = "/body/DocFragment[3]/body/p[1]/text().36"
REVISION = dict(document=DIGEST, progress=REMOTE, percentage=54 / 1880, timestamp=300)

# Hand-checked against the XHTML. The two SD panels turn within chapter 1.
# Both Paperwhites cross to chapter 2. Accept explicit and compact DOM paths.
HEADING = ("2:2:0", "The Other Key", 1419,
           "/body[1]/DocFragment[4]/body[1]/h1[1]/text()[1].0",
           "/body/DocFragment[4]/body/h1/text().0")
TURN = {
    "pw5": HEADING,
    "pw6": HEADING,
    "x4-pro": ("2:1:628", "which the swifts", 1242,
               "/body[1]/DocFragment[3]/body[1]/p[6]/text()[1].165",
               "/body/DocFragment[3]/body/p[6]/text().165"),
    "waveshare": ("2:1:406", "“I see,”", 1030,
                  "/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].0",
                  "/body/DocFragment[3]/body/p[5]/text().0"),
}
SIGN_IN = "down " + setup.LOGIN + "back "
READ = "down " * 3 + "select select select "


class Peer(Service):
    def do_GET(self):
        s = self.server
        if self.path == PULL:
            # Observe the durable file at each GET. The peer advances only
            # after the turn, never on a second GET during the initial pull.
            current = s.save.read_text() if s.save.exists() else None
            s.snapshots.append(current)
            if s.race and current == s.turned:
                s.remote = REVISION.copy()
                s.race = False
        super().do_GET()


@contextmanager
def account(device):
    with trial(device) as s:
        s.start = BOOK  # One readable EPUB, no OPDS account.
        s.mapping.unlink()
        s.server.RequestHandlerClass = Peer
        s.server.save = s.save
        s.server.snapshots = []
        s.server.turned = TURN[device][0]
        s.server.race = False
        s.server.remote = dict(document=DIGEST, progress=INCOMING,
                               percentage=694 / 1880, timestamp=100)
        yield s


class AutoSync(unittest.TestCase):
    def replay(self, s, action, *, first=False):
        # The setup driver supplies fields on stdin, strips ambient SINOPIA_*
        # variables and checks the logs and virtual card for credential leaks.
        fields = setup.ACCOUNTS[2:]
        if first:
            fields = [s.args[-1], *fields]
        keys = (setup.REMEMBER if first else setup.SETTINGS) + SIGN_IN + action
        s.server.snapshots.clear()
        calls = setup.Setup().replay(s, keys, fields)
        self.assertFalse(s.server.bad_auth)
        self.assertEqual(calls[:1], [("GET", AUTH)])
        self.assertTrue(all(call in (("GET", AUTH), ("GET", PULL), ("PUT", PUSH))
                            for call in calls), calls)
        return calls

    def test_sign_in_alone_does_not_sync(self):
        for device in PROFILES:
            with self.subTest(device=device), account(device) as s:
                calls = self.replay(s, "back", first=True)
                self.assertEqual(calls, [("GET", AUTH)])
                self.assertFalse(s.save.exists())

    def test_receive_turn_send_and_silent_restart(self):
        for device in PROFILES:
            with self.subTest(device=device), account(device) as s:
                expected, text, characters, *pointers = TURN[device]
                calls = self.replay(s, READ + "right back", first=True)
                self.assertEqual(calls.count(("PUT", PUSH)), 1, calls)
                # Recheck the peer before dispatch and read back the uploaded
                # pointer before recording the new baseline.
                self.assertEqual(calls[-3:], [("GET", PULL), ("PUT", PUSH), ("GET", PULL)])
                self.assertIsNone(s.server.snapshots[0])
                self.assertEqual(s.server.snapshots[-2:], [expected, expected])
                self.assertEqual(s.save.read_text(), expected)
                self.assertTrue(passage(expected).startswith(text))
                self.assertEqual(s.turns(), 1)
                sent = s.server.sent
                self.assertEqual(sent["document"], DIGEST)
                self.assertIn(sent["progress"], pointers)
                self.assertAlmostEqual(sent["percentage"], characters / 1880)
                self.assertGreater(sent["timestamp"], 0)
                self.assertTrue(sent["device"] and sent["device_id"])

                # Reauthenticate in a fresh process using the remembered origin.
                # Opening and closing at the same passage must not write again.
                before = s.save.stat().st_mtime_ns
                calls = self.replay(s, READ + "back")
                self.assertIn(("GET", PULL), calls)
                self.assertNotIn(("PUT", PUSH), calls)
                self.assertEqual(s.save.read_text(), expected)
                self.assertEqual(s.save.stat().st_mtime_ns, before)
                self.assertEqual(s.turns(), 1)

    def test_exact_receive_and_concurrent_change_blocks_upload(self):
        for device in PROFILES:
            with self.subTest(device=device), account(device) as s:
                calls = self.replay(s, READ, first=True)  # Clean EOF, no turn.
                self.assertIn(("GET", PULL), calls)
                self.assertNotIn(("PUT", PUSH), calls)
                self.assertEqual(s.save.read_text(), START)
                self.assertTrue(passage(START).startswith("How far out"))
                # Very short sessions may not create a statistics record.
                if s.history.exists():
                    self.assertEqual(s.turns(), 0)

                s.server.race = True
                calls = self.replay(s, READ + "right back")
                self.assertNotIn(("PUT", PUSH), calls)
                self.assertEqual(s.server.snapshots[0], START)
                self.assertEqual(s.server.snapshots[-1], TURN[device][0])
                self.assertEqual(s.server.remote, REVISION)
                self.assertEqual(s.save.read_text(), TURN[device][0])
                self.assertEqual(s.turns(), 1)


if __name__ == "__main__":
    unittest.main()
