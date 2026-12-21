"""Exercise the built --read command with a loopback BookOrbit peer on macOS/Linux.

From the repository root:
    cargo build --locked -p sinopia --no-default-features --features networking --example sync
    python3 -B platforms/desktop/tests/sync_desktop.py -v

Only the temporary copy of sync sees the fake native reader. No window,
passage map, real account or running service is required.
"""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from threading import Thread
import unittest

from sync_review import BINARY, BOOK, DIGEST, KEY, LOCAL, PASSWORD, REMOTE, ROOT


AUTH = "/api/v1/koreader/users/auth"
PUSH = "/api/v1/koreader/syncs/progress"
PULL = PUSH + "/" + DIGEST
RECEIVE = [("GET", AUTH), ("GET", PULL), ("GET", PULL)]
USER = "disposable-reader"
START = "2:0:54"   # "sea went missing" in The Tide Clock
TURN = "2:1:439"   # "need the other key"

READER = """#!/usr/bin/env python3
import os, pathlib, sys
assert sys.argv[1:] == ["--epub", "-The $Tide; Clock.epub"]
assert os.environ["SINOPIA_PROGRESS_DIR"] == "my saves"
assert not any(k.startswith(("SINOPIA_SYNC_", "SINOPIA_OPDS_")) for k in os.environ)
save = pathlib.Path("my saves/{book}.position")
pathlib.Path("opened").write_text(save.read_text() if save.exists() else "empty")
if os.environ["ACTION"] != "unchanged":
    save.write_text("{turn}")
sys.exit(7 if os.environ["ACTION"] == "fail" else 0)
"""


class BookOrbit(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, result, status=200):
        data = json.dumps(result).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def handle_sync(self):
        server = self.server
        server.calls.append((self.command, self.path))
        if (self.headers.get("X-Auth-User") != USER or self.headers.get("X-Auth-Key") != KEY
                or "Authorization" in self.headers):
            return self.reply({}, 401)
        if self.command == "GET" and self.path == AUTH:
            if server.offline:
                return self.reply({}, 503)
            return self.reply({"authorized": "OK"})
        if self.command == "GET" and self.path == PULL:
            if server.conflict and server.opened.exists():
                server.remote["timestamp"] += 1
            return self.reply(server.remote)
        if self.command == "PUT" and self.path == PUSH:
            server.remote = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            return self.reply({"document": DIGEST, "timestamp": 400})
        self.reply({}, 404)

    do_GET = do_PUT = handle_sync


class DesktopSync(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.sync = self.root / "examples/sync"
        self.sync.parent.mkdir()
        shutil.copy(BINARY, self.sync)
        child = self.root / "sinopia"
        child.write_text(READER.format(book=BOOK, turn=TURN))
        child.chmod(0o700)
        self.epub = "-The $Tide; Clock.epub"
        shutil.copyfile(ROOT / "examples/the-tide-clock.epub", self.root / self.epub)
        self.save = self.root / "my saves" / f"{BOOK}.position"
        self.save.parent.mkdir()

        server = self.server = HTTPServer(("127.0.0.1", 0), BookOrbit)
        self.addCleanup(server.server_close)
        server.remote = dict(document=DIGEST, progress=REMOTE, percentage=54 / 1880, timestamp=100)
        server.calls = []
        server.opened = self.root / "opened"
        server.offline = server.conflict = False
        thread = Thread(target=server.serve_forever, args=(0.01,))
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(server.shutdown)

    def read(self, action, *, success=True, expected=START):
        env = {k: v for k, v in os.environ.items() if not k.startswith("SINOPIA_")}
        env.update(SINOPIA_SYNC_USER=USER, SINOPIA_SYNC_PASSWORD=PASSWORD,
                   SINOPIA_SYNC_DEVICE_ID="desktop-fixture", SINOPIA_SYNC_MODIFIED="1",
                   SINOPIA_OPDS_USER="catalog-only", SINOPIA_OPDS_PASSWORD="catalog-secret",
                   SINOPIA_PROGRESS_DIR="wrong", ACTION=action)
        self.server.calls.clear()
        self.server.opened.unlink(missing_ok=True)
        origin = f"http://127.0.0.1:{self.server.server_port}"
        result = subprocess.run(
            [self.sync, "--read", "bookorbit", origin, self.epub, "my saves"],
            cwd=self.root, env=env, stdin=subprocess.DEVNULL, capture_output=True,
            timeout=10, text=True, check=False)
        output = result.stdout + result.stderr
        for secret in (USER, PASSWORD, KEY, "catalog-only", "catalog-secret"):
            self.assertNotIn(secret, output)
        self.assertEqual(result.returncode == 0, success, output)
        self.assertTrue(self.server.opened.exists(), output)
        self.assertEqual(self.server.opened.read_text(), expected)
        self.assertEqual(self.save.read_text(), TURN)
        return output

    def test_receive_before_launch_send_once_then_silent_reopen(self):
        self.read("turn")
        self.assertEqual(self.server.calls, RECEIVE + RECEIVE + [("PUT", PUSH), ("GET", PULL)])
        sent = self.server.remote
        self.assertEqual(sent["document"], DIGEST)
        self.assertIn(sent["progress"], (LOCAL, "/body/DocFragment[3]/body/p[5]/text().25"))
        self.assertEqual(sent["device_id"], "desktop-fixture")
        self.assertGreater(sent["timestamp"], 1)
        # Chapter one has 642 characters. Byte 439 in chapter two is character 413.
        self.assertAlmostEqual(sent["percentage"], (642 + 413) / 1880)
        self.read("unchanged", expected=TURN)
        self.assertEqual(self.server.calls, [("GET", AUTH), ("GET", PULL)])

    def test_failed_child_keeps_local_turn_and_never_starts_close(self):
        self.read("fail", success=False)
        self.assertEqual(self.server.calls, RECEIVE)
        self.assertEqual(self.server.remote["progress"], REMOTE)

    def test_changed_remote_requests_manual_review_without_put(self):
        self.server.conflict = True
        output = self.read("turn", success=False)
        self.assertIn("sync bookorbit ORIGIN EPUB STATE_DIR", output)
        self.assertEqual(self.server.calls, RECEIVE + [("GET", AUTH), ("GET", PULL)])

    def test_unavailable_service_still_launches_without_upload(self):
        self.server.offline = True
        self.read("turn", expected="empty")
        self.assertEqual(self.server.calls, [("GET", AUTH)])


if __name__ == "__main__":
    unittest.main()
