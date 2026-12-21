"""Exercise the simulator's actual OPDS + KOReader network path on loopback.

Use --play x4-pro to try it interactively. The account, card, simulated
client captures and HTTP peer are disposable. No production credentials.
"""
import base64
from contextlib import contextmanager
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread
import unittest
from zipfile import ZipFile

from simulator import BOOK, ID, PROFILES, SIM, passage

DIGEST = "cb7cb42d05988b4a87504f2163a6af36"
LOCAL = "/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25"
REMOTE = "/body/DocFragment[2]/body/p[1]/em/text().0"
CATALOG = "/api/v1/opds"
SYNC = "/api/v1/koreader"
AUTH = SYNC + "/users/auth"
PUSH = SYNC + "/syncs/progress"
PULL = PUSH + "/" + DIGEST
BASIC = "Basic " + base64.b64encode(b"books-only:catalog-password").decode()
KEY = hashlib.md5(b"sync-password").hexdigest()
BROWSE = "connect select"
DOWNLOAD = BROWSE + " select down select"
REVIEW = "connect down select select"


class Service(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def respond(self, data, kind="application/json", status=200):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def handle_request(self):
        book_service = self.path in (CATALOG, "/clock.epub") or self.path.startswith("/search?q=")
        auth = self.headers.get("Authorization")
        user = self.headers.get("X-Auth-User")
        key = self.headers.get("X-Auth-Key")
        self.server.credentials.append(any(v is not None for v in (auth, user, key)))
        self.server.calls.append((self.command, self.path))
        if book_service:
            allowed = auth == BASIC and user is None and key is None
        else:
            allowed = auth is None and user == "progress-only" and key == KEY
        if not allowed:
            self.server.bad_auth = True
            return self.respond(b"{}", status=401)
        if self.path == "/clock.epub":
            return self.respond(BOOK.read_bytes(), "application/epub+zip")
        if book_service:
            return self.respond(b'''<feed xmlns="http://www.w3.org/2005/Atom">
                <title>Local BookOrbit</title>
                <link rel="search" type="application/atom+xml" href="/search?q={searchTerms}"/>
                <entry><title>The Tide Clock</title><author><name>Sinopia</name></author>
                <link type="application/epub+zip" rel="http://opds-spec.org/acquisition"
                    href="/clock.epub"/></entry></feed>''', "application/atom+xml")
        if self.path == AUTH:
            return self.respond(b'{"authorized":"OK"}')
        if self.path == PULL and self.command == "GET":
            if self.server.stale and self.server.calls.count(("GET", PULL)) > 1:
                self.server.remote["timestamp"] += 1
            return self.respond(json.dumps(self.server.remote).encode())
        if self.path == PUSH and self.command == "PUT":
            length = int(self.headers["Content-Length"])
            self.server.sent = json.loads(self.rfile.read(length))
            self.server.remote = self.server.sent
            return self.respond(json.dumps(dict(document=DIGEST, timestamp=400)).encode())
        self.respond(b"{}", status=404)

    do_GET = do_PUT = handle_request


class Trial:
    def __init__(self, directory, device, server):
        self.card = directory / "card"
        self.device = device
        self.state = self.card / "Sinopia"
        self.save = self.state / f"{ID}.position"
        self.history = self.state / f"statistics/{ID}.txt"
        self.server = server
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("SINOPIA_")}
        self.env.update(SINOPIA_OPDS_USER="books-only", SINOPIA_OPDS_PASSWORD="catalog-password",
                        SINOPIA_SYNC_USER="progress-only", SINOPIA_SYNC_PASSWORD="sync-password",
                        SINOPIA_SYNC_DEVICE_ID="fixture-host", SINOPIA_SYNC_MODIFIED="200")
        self.args = [SIM, "--root", self.card, "--device", device,
                     "--bookorbit", f"http://127.0.0.1:{server.server_port}"]
        self.mapping = directory / "test.tsv"
        # The test-only server and map simulate manual client verification.
        self.mapping.write_text(
            f"sinopia-kosync\t1\tclient-verified\t{ID}\t{DIGEST}\n"
            "chapter\tbyte\txpointer\texcerpt\n"
            f"0\t54\t{REMOTE}\tsea went missing\n"
            f"1\t439\t{LOCAL}\tneed the other key\n", encoding="utf-8")
        # Give the starting shelf a distinct book so opening the first
        # readable file by mistake cannot make a download test pass.
        self.start = directory / "Welcome.epub"
        with ZipFile(BOOK) as src, ZipFile(self.start, "w") as dst:
            for item in src.infolist():
                data = src.read(item)
                if item.filename.endswith(".opf"):
                    data = data.replace(b"The Tide Clock", b"Welcome").replace(b"d9a1cc3e", b"e3a1cc3e")
                if item.filename.endswith("part 1.xhtml"):
                    data = b"<html><body><h1>Open BookOrbit</h1><p>Browse OPDS and download The Tide Clock.</p></body></html>"
                dst.writestr(item, data)

    def run(self, keys, *, mapped=False, extra=(), fail=False, native=False):
        command = list(self.args)
        if mapped:
            command.extend(["--passages", self.mapping])
        if native:
            command.extend(["--delay-ms", "15", "--demo", keys])
        else:
            command.extend(["--script", keys])
        self.server.calls.clear()
        result = subprocess.run([*command, *extra], env=self.env, timeout=40, capture_output=True, text=True)
        output = result.stdout + result.stderr
        for secret in ["books-only", "progress-only", "catalog-password", "sync-password", KEY, BASIC]:
            if secret in output:
                raise AssertionError("credential in simulator log")
        if self.server.bad_auth:
            raise AssertionError("missing or mixed credentials")
        if fail:
            if result.returncode == 0 or "Injected display failure" not in output:
                raise AssertionError(output)
        elif result.returncode != 0:
            raise AssertionError(output)
        return list(self.server.calls)

    def turns(self):
        return int(self.history.read_text().split()[3], 16)


@contextmanager
def trial(device):
    with TemporaryDirectory() as folder, HTTPServer(("127.0.0.1", 0), Service) as server:
        server.calls = []
        server.credentials = []
        server.bad_auth = server.stale = False
        server.remote = dict(document=DIGEST, progress=REMOTE, percentage=0.01, timestamp=100)
        thread = Thread(target=server.serve_forever, args=(0.02,))
        thread.start()
        try:
            yield Trial(Path(folder), device, server)
        finally:
            server.shutdown()
            thread.join()


class BookOrbit(unittest.TestCase):
    def test_x4_to_paperwhite_and_back_with_no_map(self):
        # Two independent cards and readers share only the disposable peer.
        # The server starts inside an inline emphasis. Its percentage is
        # intentionally inconsistent to detect a percentage-based restore.
        with trial("x4-pro") as card, TemporaryDirectory() as second:
            kindle = Trial(Path(second), "pw6", card.server)
            card.server.remote.update(percentage=0.84)
            pull = REVIEW + " down select down select select select"
            send = REVIEW + " down down select down select select"
            reads = [("GET", AUTH), ("GET", PULL), ("GET", PULL)]
            card.run("right")
            self.assertEqual(card.run(pull), reads)
            self.assertEqual(card.save.read_text(), "2:0:54")
            self.assertTrue(passage(card.save.read_text()).startswith("sea went missing"))
            card.run("right")
            first = card.save.read_text()
            self.assertEqual(card.run(send), [*reads, ("PUT", PUSH)])
            self.assertNotEqual(card.server.sent["progress"], REMOTE)
            kindle.run("select right right")
            self.assertNotEqual(kindle.save.read_text(), first)
            self.assertEqual(kindle.run(pull), reads)
            self.assertEqual(kindle.save.read_text(), first)
            kindle.run("select right")
            second_save = kindle.save.read_text()
            self.assertNotEqual(second_save, first)
            self.assertEqual(kindle.run(send), [*reads, ("PUT", PUSH)])
            self.assertEqual(card.run(pull), reads)
            self.assertEqual(card.save.read_text(), second_save)
            self.assertEqual(card.run(""), [])
            self.assertEqual(card.save.read_text(), second_save)
            self.assertEqual((card.turns(), kindle.turns()), (2, 3))

    def test_download_turn_review_reopen(self):
        for profile, (_, _, _, chapter, offset, text) in PROFILES.items():
            with self.subTest(profile=profile), trial(profile) as session:
                card = session.card
                calls = session.run(DOWNLOAD + " right", extra=["--book", session.start])
                self.assertEqual(calls, [("GET", CATALOG), ("GET", "/clock.epub")])
                self.assertEqual(len(list((card / "Books").glob("*.epub"))), 2)
                self.assertTrue(any(p.read_bytes() == BOOK.read_bytes() for p in (card / "Books").iterdir()))
                expected = f"2:{chapter}:{offset}"
                self.assertEqual(session.save.read_text(), expected)
                self.assertTrue(passage(expected).startswith(text))
                self.assertEqual(session.turns(), 1)
                calls = session.run(REVIEW + " select select")
                self.assertEqual(calls, [("GET", AUTH), ("GET", PULL)])
                self.assertEqual(session.save.read_text(), expected)
                self.assertEqual(session.turns(), 1)
                self.assertEqual(session.run("select" if profile.startswith("pw") else ""), [])
                self.assertEqual(session.save.read_text(), expected)

    def test_search_cancel_and_failed_display(self):
        with trial("x4-pro") as session:
            # First row is the acquisition, second row is advertised search.
            keys = BROWSE + " down select menu down down down down down down select select select"
            self.assertEqual(session.run(keys), [("GET", CATALOG), ("GET", "/search?q=a")])
            self.assertEqual(session.run(BROWSE + " select select"), [("GET", CATALOG)])
            self.assertEqual(session.run(DOWNLOAD, extra=["--fail-frame", "5"], fail=True),
                             [("GET", CATALOG)])
            self.assertEqual(len(list((session.card / "Books").iterdir())), 1)
            self.assertFalse(session.save.exists())

    @unittest.skipUnless(os.environ.get("SINOPIA_TEST_WINDOW") == "1", "requires a window server")
    def test_native(self):
        with trial("x4-pro") as session:
            keys = DOWNLOAD + " down " + REVIEW + " select select"
            calls = session.run(keys, native=True, extra=["--book", session.start])
            self.assertEqual(calls, [("GET", CATALOG), ("GET", "/clock.epub"),
                                     ("GET", AUTH), ("GET", PULL)])
            self.assertEqual(session.save.read_text(), "2:1:0")
            self.assertEqual(session.turns(), 1)

    def test_confirm_and_recheck(self):
        for action in ["use", "push", "stale", "cancel"]:
            with self.subTest(action=action), trial("x4-pro") as session:
                session.run("down")
                session.save.write_text("2:1:439")
                session.server.stale = action == "stale"
                decision = " down down select" if action == "push" else " down select"
                confirm = " select" if action == "cancel" else " down select"
                calls = session.run(REVIEW + decision + confirm, mapped=True)
                expected = [("GET", AUTH), ("GET", PULL)]
                if action != "cancel":
                    expected.append(("GET", PULL))
                if action == "push":
                    expected.append(("PUT", PUSH))
                self.assertEqual(calls, expected)
                if action == "push":
                    self.assertEqual(session.server.sent["progress"], LOCAL)
                self.assertEqual(session.save.read_text(), "2:0:54" if action == "use" else "2:1:439")
                self.assertEqual(session.turns(), 1)

    def test_present_restored_passage_then_undo(self):
        use = REVIEW + " down select down select"
        for profile in ["x4-pro", "pw5"]:
            with self.subTest(profile=profile), trial(profile) as session:
                start = "select " if profile.startswith("pw") else ""
                session.run(start + "right")
                session.save.write_text("2:1:439")
                # A rejected status frame immediately before commit stops
                # the review before the confirmation GET and before any write.
                calls = session.run(use, mapped=True, extra=["--fail-frame", "11"], fail=True)
                self.assertEqual(calls, [("GET", AUTH), ("GET", PULL)])
                self.assertEqual(session.save.read_text(), "2:1:439")
                for action, keys, expected in [
                    ("undo", " down select down select select", "2:1:439"),
                    ("restore", " select select", "2:0:54"),
                ]:
                    frames = session.card.parent / action
                    reopened = session.card.parent / (action + "-offline")
                    calls = session.run(use + keys, mapped=True, extra=["--frames", frames])
                    self.assertEqual(calls, [("GET", AUTH), ("GET", PULL), ("GET", PULL)])
                    self.assertEqual(session.save.read_text(), expected)
                    self.assertEqual(session.run(start, extra=["--frames", reopened]), [])
                    last = sorted(frames.glob("*.pgm"))[-1].read_bytes()
                    self.assertEqual(last, sorted(reopened.glob("*.pgm"))[-1].read_bytes())
                    self.assertEqual(session.save.read_text(), expected)
                    self.assertEqual(session.turns(), 1)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--play" and sys.argv[2] in PROFILES:
        with trial(sys.argv[2]) as session:
            print("Disposable local BookOrbit. Open BookOrbit, browse OPDS and download The Tide Clock.")
            subprocess.run([*session.args, "--book", session.start], env=session.env, check=True)
    else:
        unittest.main()
