"""Run against the built desktop example, with simulated captures on loopback."""

import hashlib
import json
import os
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
import subprocess
import tempfile
from threading import Thread
import unittest


BOOK = "9ad7e5a436520384"
DIGEST = "cb7cb42d05988b4a87504f2163a6af36"
LOCAL = "/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25"
REMOTE = "/body/DocFragment[2]/body/p[1]/em/text().0"
PASSWORD = "disposable password"
KEY = hashlib.md5(PASSWORD.encode()).hexdigest()
ROOT = Path(__file__).resolve().parents[3]
BINARY = Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target")) / "debug/examples/sync"


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def service(self):
        case = self.server.case
        size = int(self.headers.get("Content-Length", "0"))
        case.requests.append((self.command, self.path, self.headers, self.rfile.read(size)))
        status = 200
        if self.path.endswith("/users/auth"):
            result = {"authorized": "OK"}
        elif self.command == "GET":
            if len(case.requests) == 3:
                case.on_confirm()
            result = case.remote
        else:
            status = case.put_status
            result = {"document": DIGEST, "timestamp": 400}
        data = json.dumps(result).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_PUT = service


class SyncReview(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.epub = self.root / "book.epub"
        self.epub.write_bytes((ROOT / "examples/the-tide-clock.epub").read_bytes())
        self.save = self.root / f"{BOOK}.position"
        self.save.write_bytes(b"2:1:439")
        self.mapping = self.root / "test.tsv"
        # Simulate the manual verification step only in this temporary directory.
        self.mapping.write_text(
            f"sinopia-kosync\t1\tclient-verified\t{BOOK}\t{DIGEST}\n"
            "chapter\tbyte\txpointer\texcerpt\n"
            f"0\t54\t{REMOTE}\tsea went missing\n"
            f"1\t439\t{LOCAL}\tneed the other key\n",
            encoding="utf-8",
        )
        self.remote = dict(document=DIGEST, progress=REMOTE, percentage=0.01, timestamp=100)
        self.put_status = 200
        self.on_confirm = lambda: None
        self.server = HTTPServer(("127.0.0.1", 0), Fixture)
        self.server.case = self
        self.addCleanup(self.server.server_close)
        thread = Thread(target=self.server.serve_forever, args=(0.01,))
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(self.server.shutdown)

    def run_review(self, service, choices, *, mapped=True, fat=False, time="200"):
        self.requests = []
        origin = f"http://127.0.0.1:{self.server.server_port}"
        args = [BINARY, service, origin, self.epub, self.root]
        if mapped:
            args.append(self.mapping)
        if fat:
            args.append("--fat")
        env = {k: v for k, v in os.environ.items() if not k.startswith("SINOPIA_")}
        env.update(SINOPIA_SYNC_USER="disposable-user", SINOPIA_SYNC_PASSWORD=PASSWORD,
                   SINOPIA_SYNC_DEVICE_ID="test-host")
        if time:
            env["SINOPIA_SYNC_MODIFIED"] = time
        run = subprocess.run(args, input=choices, env=env, capture_output=True,
                             timeout=10, text=True, check=False)
        for secret in (PASSWORD, KEY, "disposable-user"):
            self.assertNotIn(secret, run.stdout + run.stderr)
        prefix = "/api/v1/koreader" if service == "bookorbit" else ""
        paths = ["/users/auth", f"/syncs/progress/{DIGEST}",
                 f"/syncs/progress/{DIGEST}", "/syncs/progress"]
        for index, (method, path, headers, _) in enumerate(self.requests):
            self.assertEqual(path, prefix + paths[index])
            self.assertEqual(method, "PUT" if index == 3 else "GET")
            self.assertEqual(headers["X-Auth-User"], "disposable-user")
            self.assertEqual(headers["X-Auth-Key"], KEY)
            self.assertIsNone(headers["Authorization"])
            accept = "application/json" if prefix else "application/vnd.koreader.v1+json"
            self.assertEqual(headers["accept"], accept)
        return run

    def test_keep_restore_and_undo(self):
        for service in ("kosync", "bookorbit"):
            for choices, gets, expected in (("keep\n", 2, b"2:1:439"),
                                             ("use\nundo\n", 3, b"2:1:439"),
                                             ("use\n\n", 3, b"2:0:54")):
                with self.subTest(service=service, choices=choices):
                    result = self.run_review(service, choices, fat=service == "bookorbit")
                    self.assertEqual(result.returncode, 0, result)
                    self.assertEqual(len(self.requests), gets)
                    self.assertEqual(self.save.read_bytes(), expected)
            self.save.write_bytes(b"2:1:439")

    def test_push_and_pending_are_one_shot(self):
        for service in ("kosync", "bookorbit"):
            for self.put_status in (200, 202):
                result = self.run_review(service, "push\npush\n")
                self.assertEqual(result.returncode == 0, self.put_status == 200, result)
                self.assertEqual(len(self.requests), 4)
                data = json.loads(self.requests[-1][-1])
                self.assertEqual(data["progress"], LOCAL)
                self.assertEqual(data["document"], DIGEST)
                self.assertEqual(data["device_id"], "test-host")
                self.assertTrue(0 < data["percentage"] < 1)
                self.assertEqual(data.get("timestamp"), 200 if service == "bookorbit" else None)
                self.assertEqual(self.save.read_bytes(), b"2:1:439")

    def test_epub_without_map_restores_and_sends_a_reusable_pointer(self):
        for service in ("kosync", "bookorbit"):
            with self.subTest(service=service):
                # No TSV. A deliberately different percentage must not win.
                self.remote.update(progress=REMOTE, percentage=0.82)
                result = self.run_review(service, "use\n\n", mapped=False)
                self.assertEqual(result.returncode, 0, result)
                self.assertEqual(self.save.read_bytes(), b"2:0:54")
                self.assertIn("sea went missing", result.stdout)
                self.assertEqual(len(self.requests), 3)
                self.save.write_bytes(b"2:1:439")
                result = self.run_review(service, "push\n", mapped=False)
                self.assertEqual(result.returncode, 0, result)
                self.assertEqual(len(self.requests), 4)
                data = json.loads(self.requests[-1][-1])
                self.assertEqual(data["document"], DIGEST)
                self.assertIn("/DocFragment[3]/", data["progress"])
                self.remote.update(progress=data["progress"])
                self.save.write_bytes(b"2:0:54")
                result = self.run_review(service, "use\n\n", mapped=False)
                self.assertEqual(result.returncode, 0, result)
                self.assertEqual(self.save.read_bytes(), b"2:1:439")

    def test_percentage_needs_a_separate_choice_and_never_unlocks_push(self):
        self.remote.update(progress=None, percentage=0.03)
        for choice in ("push", "use", ""):
            result = self.run_review("bookorbit", choice + "\n", mapped=False)
            self.assertEqual(result.returncode, 0, result)
            self.assertIn("Estimated from percentage", result.stdout)
            self.assertIn("went missing", result.stdout)
            self.assertEqual(len(self.requests), 2)
            self.assertEqual(self.save.read_bytes(), b"2:1:439")
        result = self.run_review("bookorbit", "near\nundo\n", mapped=False)
        self.assertEqual(result.returncode, 0, result)
        self.assertEqual(len(self.requests), 3)
        self.assertEqual(self.save.read_bytes(), b"2:1:439")
        self.on_confirm = lambda: self.remote.update(percentage=0.9)
        result = self.run_review("bookorbit", "near\n", mapped=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(len(self.requests), 3)
        self.assertEqual(self.save.read_bytes(), b"2:1:439")

    def test_unknown_or_missing_evidence(self):
        self.run_review("bookorbit", "push\n", time=None)
        self.assertEqual(len(self.requests), 2)
        self.remote["progress"] = None
        self.run_review("bookorbit", "use\n")
        self.assertEqual(len(self.requests), 2)
        self.assertEqual(self.save.read_bytes(), b"2:1:439")
        self.mapping.write_text("not a map")
        self.assertNotEqual(self.run_review("kosync", "push\n").returncode, 0)
        self.assertFalse(self.requests)

    def test_changed_during_confirmation(self):
        for action in ("use", "push"):
            self.on_confirm = lambda: self.remote.update(timestamp=self.remote["timestamp"] + 1)
            self.assertNotEqual(self.run_review("kosync", action + "\n").returncode, 0)
            self.assertEqual(len(self.requests), 3)
            self.assertEqual(self.save.read_bytes(), b"2:1:439")
            self.on_confirm = lambda: self.save.write_bytes(b"2:0:18")
            self.assertNotEqual(self.run_review("bookorbit", action + "\n").returncode, 0)
            self.assertEqual(len(self.requests), 3)
            self.assertEqual(self.save.read_bytes(), b"2:0:18")
            self.save.write_bytes(b"2:1:439")
        self.on_confirm = lambda: self.epub.write_bytes(self.epub.read_bytes() + b"changed")
        self.assertNotEqual(self.run_review("kosync", "push\n").returncode, 0)
        self.assertEqual(len(self.requests), 3)


if __name__ == "__main__":
    unittest.main()
