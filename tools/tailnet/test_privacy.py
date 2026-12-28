"""Exercise the complete publication boundary with disposable reader state."""

from contextlib import closing, redirect_stderr, redirect_stdout
from http.client import HTTPConnection
from io import StringIO
import json
from pathlib import Path
import tempfile
from threading import Thread
import unittest
from unittest.mock import patch
from zipfile import ZipFile


HOST = "books.example.ts.net"
BOOK = "9ad7e5a436520384"  # examples/the-tide-clock.epub
DOWNLOAD = "/books/0001.epub"
ASSETS = set("""
    index.html reader.js reader.css mark.svg coast.svg books.mjs cache.mjs
    dictionary.css dictionary.mjs library.css library.mjs statistics.css
    statistics.mjs sync.mjs notes.mjs position.mjs preferences.mjs shelf.mjs sinopia_web.js
    sinopia_web_bg.wasm font-license.txt the-tide-clock.txt the-tide-clock.epub
""".split())


def inventory(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob("*") if p.is_file()}


class PublicationPrivacy(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        root = Path(area.name).resolve()
        # Observe even partially built snapshots that never yield a file map.
        self.exports = root / "exports"
        self.exports.mkdir()
        tempdir = patch.object(tempfile, "tempdir", str(self.exports))
        tempdir.start()
        self.addCleanup(tempdir.stop)

        self.web = root / "private-source"
        self.web.mkdir()
        for name in ASSETS | {"shelf.css"}:
            (self.web / name).write_bytes(name.encode())
        sample = Path(__file__).resolve().parents[2] / "examples/the-tide-clock.epub"
        (self.web / sample.name).write_bytes(sample.read_bytes())
        self.book = self.web / "Chosen.epub"
        # Distinguish both books from the Web sample without changing the text.
        for name, marker in [(self.book.name, b"explicit-copy"), ("Diary.epub", b"private-diary")]:
            path = self.web / name
            path.write_bytes(sample.read_bytes())
            with ZipFile(path, "a") as epub:
                epub.comment = marker

        # Desktop v1 checkpoints (CRC32), FAT totals and marks (FNV-1a),
        # and a chapter anchor also used by Web position export.
        self.private = {
            f"statistics/{BOOK}/1.session": f"1 {BOOK} 1 5 true 1 439 3 20301:87321 -:11234 500e8c35\n",
            f"statistics/{BOOK}/2.session": f"1 {BOOK} 2 3 true 1 439 1 20302:81342 1e2fa589\n",
            f"statistics/{BOOK}/writer.lock": "",
            f"progress/{BOOK}.position": "2:1:439",
            f"Sinopia/{BOOK}.position": "2:1:439",
            f"Sinopia/statistics/{BOOK}.txt": f"1 {BOOK} 2 4 2beb9 df021c9f\n",
            f"Sinopia/library/{BOOK}.txt": f"1 {BOOK} 10 fa968790\n",
            "Sinopia/last.id": BOOK,
            "Sinopia/last.txt": "Diary.epub",
            "Sinopia/dictionary.ifo": "bookname=private-lexicon",
            "Sinopia/dictionary.idx": "private-index",
            "Sinopia/dictionary.dict": "private-definition",
            ".env": "SINOPIA_SYNC_PASSWORD=private-sync\nSINOPIA_OPDS_PASSWORD=private-opds",
            "future-state.blob": "private-unknown",
        }
        for name, text in self.private.items():
            path = self.web / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
        self.original = inventory(self.web)

    def tearDown(self):
        self.assertEqual(list(self.exports.iterdir()), [])
        self.assertEqual(inventory(self.web), self.original)

    def assert_public(self, data):
        for marker in (b"private-", b"Diary", BOOK.encode(), b"2:1:439", b"20301:87321",
                       b"20302:81342", b"2beb9", b"SINOPIA_SYNC_", b"SINOPIA_OPDS_"):
            self.assertNotIn(marker, data)

    def test_only_explicit_book_and_reader_are_published(self):
        import share

        with share.snapshot(self.web, [self.book]) as files:
            expected = {"/", "/opds.xml", "/shelf.json", DOWNLOAD} | {"/" + n for n in ASSETS}
            self.assertEqual(files.keys() - {"/shelf.css"}, expected)
            self.assertEqual(files["/"], files["/index.html"])
            staged = {p for p in self.exports.rglob("*") if p.is_symlink() or not p.is_dir()}
            self.assertEqual(staged, set(files.values()))
            for path in files.values():
                self.assertFalse(path.is_symlink())
                self.assertTrue(path.resolve().is_relative_to(self.exports.resolve()))
                self.assert_public(path.read_bytes())
            self.assertEqual(files[DOWNLOAD].read_bytes(), self.book.read_bytes())
            self.assertEqual(json.loads(files["/shelf.json"].read_bytes()), {
                "version": 1, "books": [
                    {"title": "Chosen", "path": DOWNLOAD, "bytes": self.book.stat().st_size}
                ]
            })
            self.assertIn(DOWNLOAD[1:].encode(), files["/opds.xml"].read_bytes())

    def request(self, address, path, method="GET", host=HOST):
        with closing(HTTPConnection(*address, timeout=3)) as client:
            client.request(method, path, headers={"Host": host})
            with client.getresponse() as response:
                body = response.read()
                self.assert_public(response.headers.as_bytes() + body)
                if response.status != 200:
                    self.assertNotIn(b"explicit-copy", body)
                    self.assertNotIn(b"Chosen", body)
                return response.status, body

    def test_served_bytes_and_rejections_keep_state_private(self):
        import server
        import share

        log = StringIO()
        with share.snapshot(self.web, [self.book]) as files, redirect_stderr(log), redirect_stdout(log):
            with server.make_server(files, HOST, 0) as httpd:
                address = httpd.server_address
                self.assertEqual(address[0], "127.0.0.1")
                worker = Thread(target=httpd.serve_forever, args=(0.01,))
                worker.start()
                try:
                    for route, path in files.items():
                        with self.subTest(route=route):
                            self.assertEqual(self.request(address, route), (200, path.read_bytes()))
                    blocked = [
                        *self.private, "Diary.epub", self.book.name, "books/0002.epub",
                        "books/../.env", "shelf.json?private-query",
                    ]
                    for name in blocked:
                        with self.subTest(name=name):
                            self.assertIn(self.request(address, "/" + name)[0], range(400, 500))
                    status, _ = self.request(address, DOWNLOAD, host="private-host.invalid")
                    self.assertIn(status, range(400, 500))
                    status, _ = self.request(address, DOWNLOAD, method="POST")
                    self.assertIn(status, (400, 403, 405, 501))
                finally:
                    httpd.shutdown()
                    worker.join()
        self.assert_public(log.getvalue().encode())

    def test_failed_staging_and_interrupted_share_leave_no_export(self):
        import share

        for invalid in [self.web / ".env", self.web / "missing.epub"]:
            with self.subTest(invalid=invalid), self.assertRaises((ValueError, OSError)):
                with share.snapshot(self.web, [self.book, invalid]):
                    self.fail("partial selection published")
            self.assertEqual(list(self.exports.iterdir()), [])
        with self.assertRaisesRegex(RuntimeError, "interrupted"):
            with share.snapshot(self.web, [self.book]) as files:
                self.assertTrue(files[DOWNLOAD].is_file())
                raise RuntimeError("interrupted")
