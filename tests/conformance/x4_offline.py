"""Headless X4 Pro reading with a configured, observable BookOrbit peer.

Build the default simulator, then run python3 -B tests/conformance/x4_offline.py -v.
The loopback peer observes only host connections to its own address.
"""
from contextlib import contextmanager
from hashlib import sha256
import unittest

from bookorbit import AUTH, BASIC, CATALOG, DOWNLOAD, KEY, PULL, REVIEW, Service, trial
import setup
from simulator import BOOK, passage


TURN = "tap:468,400"
SHELF_AND_BACK = "tap:240,790 tap:240,96"
DOWNLOAD_PATH = "/clock.epub"
SYNC_LIMIT = 16 * 1024
USE_REMOTE = REVIEW + " down select down select"


class Peer(Service):
    def setup(self):
        # Count even a connection which sends no recognized HTTP method.
        self.server.connections += 1
        self.request.settimeout(3)
        super().setup()

    def respond(self, data, kind="application/json", status=200):
        # The normal handler checks account separation and records the request
        # before we substitute the faulty reply.
        if self.path == DOWNLOAD_PATH and status == 200:
            self.send_response(200)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data[:len(data) // 2])
            self.close_connection = True
        elif self.path == PULL and self.server.calls.count(("GET", PULL)) == 2:
            # Valid, unchanged JSON. No Content-Length, so the stream itself
            # must be capped. Only trailing whitespace differs between trials.
            self.send_response(200)
            self.send_header("Content-Type", kind)
            self.end_headers()
            self.wfile.write(data.ljust(self.server.confirmation_size, b" "))
            self.close_connection = True
        else:
            super().respond(data, kind, status)


@contextmanager
def configured(confirmation_size=SYNC_LIMIT):
    with trial("x4-pro") as s:
        s.server.connections = 0
        s.server.confirmation_size = confirmation_size
        s.server.RequestHandlerClass = Peer
        yield s


class Offline(unittest.TestCase):
    def replay(self, s, name, keys, expected=()):
        # Trial.run passes both disposable logins and --bookorbit, checks the
        # logs for credentials, and runs a new process with a bounded timeout.
        frames = s.card.parent / name
        before = s.server.connections
        calls = s.run(keys, extra=["--frames", frames])
        self.assertEqual(calls, [("GET", path) for path in expected])
        # This fixture uses HTTP/1.0 and closes after each response.
        self.assertEqual(s.server.connections - before, len(expected))
        for path in s.card.rglob("*"):
            data = path.read_bytes() if path.is_file() else b""
            for secret in [*setup.ACCOUNTS, KEY, BASIC.split()[1]]:
                if secret in path.name or secret.encode() in data:
                    self.fail("Account data persisted on the virtual card")
        return [sha256(p.read_bytes()).digest() for p in sorted(frames.glob("*.pgm"))]

    def check_page(self, s, position="2:1:0", text="The Green Buoy", turns=1):
        self.assertEqual(s.save.read_text(), position)
        self.assertTrue(passage(position).startswith(text))
        self.assertEqual(s.turns(), turns)

    def test_launch_credentials_do_not_connect_on_open_touch_shelf_close_or_restart(self):
        with configured() as s:
            opening, = self.replay(s, "open", "")
            self.assertFalse(s.save.exists())
            first, turned, shelf, returned = self.replay(s, "read", TURN + " " + SHELF_AND_BACK)
            self.assertEqual(first, opening)
            self.assertNotEqual(turned, opening)
            self.assertNotIn(shelf, (first, turned))
            self.assertEqual(returned, turned)
            self.check_page(s)
            resumed, = self.replay(s, "restart", "")
            self.assertEqual(resumed, turned)
            before, wake = self.replay(s, "sleep", "sleep connect select right wake")
            self.assertEqual((before, wake), (turned, turned))
            self.check_page(s)
            self.assertEqual(s.server.connections, 0)

    def test_signed_in_reading_and_remembered_server_restart(self):
        with configured() as s:
            s.start = BOOK
            driver = setup.Setup()
            login = setup.REMEMBER + setup.LOGIN + "down " + setup.LOGIN
            # Leave both accounts signed in, return to the ordinary reader.
            keys = login + "back back " + TURN + " " + SHELF_AND_BACK
            calls = driver.replay(s, keys, [s.args[-1], *setup.ACCOUNTS])
            self.assertEqual(calls, [("GET", CATALOG), ("GET", AUTH)])
            self.assertFalse(s.server.bad_auth)
            self.assertEqual((s.state / "bookorbit.origin").read_text(),
                             f"Sinopia BookOrbit v1\n{s.args[-1]}\n")
            self.check_page(s)
            # No launch override. Both account pairs remain available in the
            # environment, but the saved origin alone grants no network access.
            self.assertEqual(driver.replay(s, SHELF_AND_BACK, ambient=True), [])
            self.check_page(s)
            self.assertEqual(s.server.connections, 2)

    def test_manual_sync_confirmation_at_the_limit_can_restore(self):
        with configured() as s:
            self.replay(s, "read", TURN)
            self.replay(s, "sync", USE_REMOTE + " select select", [AUTH, PULL, PULL])
            self.check_page(s, "2:0:54", "sea went missing")

    def test_oversize_manual_sync_confirmation_preserves_the_save(self):
        with configured(SYNC_LIMIT + 1) as s:
            saved = self.replay(s, "read", TURN)[-1]
            self.check_page(s)
            before = s.save.stat().st_mtime_ns
            # Explicitly choose Use remote and confirm. The second GET fails.
            pages = self.replay(s, "sync", USE_REMOTE + " select", [AUTH, PULL, PULL])
            self.assertEqual(pages[-1], saved)
            self.assertEqual(s.save.stat().st_mtime_ns, before)
            self.check_page(s)
            self.assertEqual(self.replay(s, "restart", ""), [saved])
            self.check_page(s)

    def test_interrupted_import_returns_to_the_book_and_can_turn_offline(self):
        with configured() as s:
            opened, saved = self.replay(s, "read", TURN)
            self.check_page(s)
            books = s.card / "Books"
            original, = books.iterdir()
            # Dismiss the error, leave catalog and BookOrbit, then turn back
            # in the same process. No retry or automatic sync is authorized.
            pages = self.replay(s, "download", DOWNLOAD + " select back back tap:12,400",
                                [CATALOG, DOWNLOAD_PATH])
            self.assertEqual(pages[-2:], [saved, opened])
            self.assertEqual(list(books.iterdir()), [original])
            self.assertTrue(original.read_bytes() == BOOK.read_bytes())
            self.check_page(s, "2:0:0", "The Harbour Bell", 2)
            self.assertEqual(self.replay(s, "restart", ""), [opened])
            self.check_page(s, "2:0:0", "The Harbour Bell", 2)


if __name__ == "__main__":
    unittest.main()
