import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from urllib.parse import urljoin
from xml.etree import ElementTree as ET
from zipfile import ZIP_DEFLATED, ZipFile

import catalog


SAMPLE = (Path(__file__).resolve().parents[2] / "examples/the-tide-clock.epub").read_bytes()
ATOM = "{http://www.w3.org/2005/Atom}"


class Catalog(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.book = self.root / "The Tide Clock.epub"
        self.book.write_bytes(SAMPLE)

    def scratch(self):
        directory = TemporaryDirectory(dir=self.root)
        self.addCleanup(directory.cleanup)
        return Path(directory.name)

    def reject(self, *books):
        dest = self.scratch()
        with self.assertRaises((ValueError, OSError)):
            catalog.stage(list(books), dest)
        self.assertFalse((dest / "shelf.json").exists())
        self.assertFalse((dest / "opds.xml").exists())

    def test_explicit_snapshot_and_both_catalogs(self):
        private = self.root / "private"
        private.mkdir()
        (private / "unlisted.epub").write_bytes(SAMPLE)
        (private / "history.txt").write_text("do not share")
        special = private / '''Été & <link> "' ?#% 🌊.EPUB'''
        special.write_bytes(SAMPLE)
        with ZipFile(special, "a") as archive:
            archive.comment = b"different bytes"
        original = special.read_bytes()
        dest = self.scratch()
        files = catalog.stage([self.book, special], dest)
        self.book.unlink()
        special.write_bytes(b"changed")
        self.assertEqual(set(files), {
            "/shelf.json", "/opds.xml", "/books/0001.epub", "/books/0002.epub",
        })
        for route, target in files.items():
            self.assertEqual(target, dest / route[1:])
            self.assertTrue(target.is_absolute() and target.is_file())
            self.assertFalse(target.is_symlink())
        self.assertEqual(set(files.values()), {p for p in dest.rglob("*") if p.is_file()})
        self.assertEqual(files["/books/0001.epub"].read_bytes(), SAMPLE)
        self.assertEqual(files["/books/0002.epub"].read_bytes(), original)

        shelf = files["/shelf.json"].read_text(encoding="utf-8")
        books = [
            {"title": "The Tide Clock", "path": "/books/0001.epub", "bytes": 3417},
            {"title": special.stem, "path": "/books/0002.epub", "bytes": len(original)},
        ]
        self.assertEqual(json.loads(shelf), {"version": 1, "books": books})
        xml = files["/opds.xml"].read_bytes()
        self.assertNotIn(b"private", xml)
        feed = ET.fromstring(xml)
        self.assertEqual(feed.tag, ATOM + "feed")
        entries = feed.findall(ATOM + "entry")
        for entry, book in zip(entries, books, strict=True):
            self.assertEqual(entry.findtext(ATOM + "title"), book["title"])
            link, = entry.findall(ATOM + "link")
            self.assertEqual(link.get("rel"), "http://opds-spec.org/acquisition")
            self.assertEqual(link.get("type"), "application/epub+zip")
            self.assertEqual(link.get("href"), book["path"][1:])
            self.assertEqual(urljoin("/opds.xml", link.get("href")), book["path"])

    def test_full_shelf_and_utf8_byte_limit(self):
        exact = self.root / ("é" * 100 + ".epub")
        over = self.root / ("x" * 199 + "🌊.epub")
        escaped = self.root / ('"' * 200 + ".epub")
        for book in [exact, over, escaped]:
            book.write_bytes(SAMPLE)
        files = catalog.stage([exact, over] + [escaped] * 62, self.scratch())
        self.assertEqual(len(files), 66)
        shelf = files["/shelf.json"].read_bytes()
        self.assertLessEqual(len(shelf), 64 << 10)
        books = json.loads(shelf)["books"]
        self.assertEqual(books[0]["title"], exact.stem)
        self.assertEqual(books[1]["title"], "x" * 199)
        self.assertEqual(books[-1]["path"], "/books/0064.epub")
        self.assertEqual(files[books[-1]["path"]].read_bytes(), SAMPLE)
        self.assertEqual(len(ET.parse(files["/opds.xml"]).findall(ATOM + "entry")), 64)

    def test_count_and_size_preflight(self):
        self.reject()
        self.reject(*([self.book] * 65))
        size = len(SAMPLE)
        with patch.object(catalog, "MAX_BOOK", size), patch.object(catalog, "MAX_TOTAL", size * 2):
            catalog.stage([self.book, self.book], self.scratch())
            self.reject(self.book, self.book, self.book)
        with self.book.open("wb") as source:
            source.truncate(64 << 20)
            with patch.object(catalog, "_copy", side_effect=AssertionError):
                self.reject(*([self.book] * 9))
                source.truncate((64 << 20) + 1)
                self.reject(self.book)

    def test_invalid_names_and_non_files(self):
        for name in ["book.txt", ".epub", "   .epub", "a\nb.epub", "a\x1b.epub", "a\u202eb.epub"]:
            with self.subTest(name=name):
                path = self.root / name
                path.write_bytes(SAMPLE)
                self.reject(path)
        self.reject(self.root / "missing.epub")
        folder = self.root / "directory.epub"
        folder.mkdir()
        self.reject(folder)
        link = self.root / "link.epub"
        link.symlink_to(self.book)
        self.reject(link)
        link.unlink()
        link.hardlink_to(self.book)
        self.reject(link)
        if hasattr(os, "mkfifo"):
            pipe = self.root / "pipe.epub"
            os.mkfifo(pipe)
            self.reject(pipe)

    def test_invalid_archive_and_incomplete_selection(self):
        bad = self.root / "bad.epub"
        for data in [
            b"", b"not an EPUB", SAMPLE[:-1], SAMPLE.replace(b"PK\x01\x02", b"oops"),
            SAMPLE.replace(b"application/epub+zip", b"application/epub+txt"),
            SAMPLE[:-6] + b"\xff" * 4 + SAMPLE[-2:],  # oversized central directory offset
        ]:
            bad.write_bytes(data)
            self.reject(self.book, bad)
        for mime, container in [("text/plain", True), ("application/epub+zip", False)]:
            with ZipFile(bad, "w") as archive:
                archive.writestr("mimetype", mime)
                if container:
                    archive.writestr("META-INF/container.xml", "<container/>")
            self.reject(bad)

    def test_multichunk_copy_never_extracts_or_decompresses_entries(self):
        with ZipFile(self.book, "a") as archive:
            archive.writestr("../escape", b"z" * (2 << 20), compress_type=ZIP_DEFLATED)
            archive.writestr("padding", b"x" * (2 * catalog.CHUNK))
        with patch.object(ZipFile, "open", side_effect=AssertionError):
            files = catalog.stage([self.book], self.scratch())
        self.assertEqual(files["/books/0001.epub"].read_bytes(), self.book.read_bytes())
        self.assertFalse((self.root / "escape").exists())

    def test_source_replaced_after_preflight(self):
        opener = catalog._open_source

        def swap(name, flags):
            replacement = self.root / "other.epub"
            replacement.write_bytes(SAMPLE)
            replacement.replace(self.book)
            return opener(name, flags)

        with patch.object(catalog, "_open_source", swap):
            self.reject(self.book)

    def test_growing_or_truncated_source_during_copy(self):
        def changing_file(*args, **kwargs):
            source = open(*args, **kwargs)
            read = source.read

            def change_after_first_read(count):
                self.assertLessEqual(count, 128)
                data = read(count)
                if source.tell() == 128:
                    with self.book.open("r+b") as writer:
                        writer.truncate(size)
                return data

            source.read = change_after_first_read
            return source

        with patch.object(catalog, "CHUNK", 128), patch("catalog.open", changing_file):
            for size in (len(SAMPLE) + 1, len(SAMPLE) - 1):
                self.book.write_bytes(SAMPLE)
                self.reject(self.book)

    def test_never_clobber_existing_destinations(self):
        for name in ["books", "opds.xml", "shelf.json"]:
            dest = self.scratch()
            target = dest / name
            target.symlink_to(self.book)
            with self.assertRaises(OSError):
                catalog.stage([self.book], dest)
            self.assertEqual(self.book.read_bytes(), SAMPLE)
