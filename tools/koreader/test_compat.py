import csv
from hashlib import md5
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile

import compat


def fixtures(name):
    with (compat.HERE / name).open(encoding="utf-8", newline="") as rows:
        yield from csv.DictReader(rows, delimiter="\t")


def setUpModule():
    compat.build()


class Identity(unittest.TestCase):
    def test_upstream_vectors_and_local_book_id(self):
        with TemporaryDirectory() as temp:
            copies = compat.prepare(Path(temp))
            original, renamed, repacked = copies
            self.assertEqual(original.read_bytes(), compat.SAMPLE.read_bytes())
            self.assertEqual(original.read_bytes(), renamed.read_bytes())
            self.assertNotEqual(original.read_bytes(), repacked.read_bytes())
            with ZipFile(original) as src, ZipFile(repacked) as dst:
                self.assertEqual(src.namelist(), dst.namelist())
                for name in src.namelist():
                    self.assertEqual(src.read(name), dst.read(name))
            for path, row in zip(copies, fixtures("upstream.tsv"), strict=True):
                with self.subTest(file=path.name):
                    self.assertEqual(path.name, row["file"])
                    self.assertEqual(compat.fingerprint(path), row["partial_md5_checksum"])
                    self.assertEqual(compat.sinopia(path, 0)[0], row["book_id"])

    def test_sampling_skips_gaps_and_includes_short_final_block(self):
        # Cover seeks beyond the end of the original 3417-byte sample.
        with TemporaryDirectory() as temp:
            path = Path(temp) / "blocks"
            data = bytearray(i % 251 for i in range(16407))
            sampled = data[:2048] + data[4096:5120] + data[16384:]
            expected = md5(sampled, usedforsecurity=False).hexdigest()
            path.write_bytes(data)
            self.assertEqual(compat.fingerprint(path), expected)
            data[2048] ^= 1
            path.write_bytes(data)
            self.assertEqual(compat.fingerprint(path), expected)
            data[-1] ^= 1
            path.write_bytes(data)
            self.assertNotEqual(compat.fingerprint(path), expected)


class Positions(unittest.TestCase):
    def test_synthetic_passages_in_both_directions_and_real_reader_restore(self):
        anchors = [[], [], []]
        for row in fixtures("synthetic.tsv"):
            pointer = row["pointer"]
            chapter, byte = int(row["chapter"]), int(row["byte"])
            with self.subTest(pointer=pointer):
                item, at = compat.locate(compat.SAMPLE, pointer)
                self.assertEqual((item.chapter, at), (chapter, byte))
                self.assertEqual(item.push(byte, compact=pointer.startswith("/body/")), pointer)
                self.assertTrue(item.text[at:].decode().startswith(row["passage"]))
                anchors[chapter].append(byte)
        for chapter, offsets in enumerate(anchors):
            self.assertTrue(offsets)
            compat.sinopia(compat.SAMPLE, chapter, offsets)

    def test_every_byte_including_separators_and_utf8_continuations(self):
        counts = []
        for chapter in range(3):
            item = compat.Chapter(compat.SAMPLE, chapter)
            mapped = 0
            for at, value in enumerate(item.text):
                if value == 10 or value & 0xC0 == 0x80:
                    with self.assertRaises(ValueError):
                        item.push(at)
                else:
                    for compact in (False, True):
                        self.assertEqual(item.pull(item.push(at, compact)), at)
                    mapped += 1
            counts.append(mapped)
            for bad in (-1, len(item.text)):
                with self.assertRaises(ValueError):
                    item.push(bad)
        self.assertEqual(counts, [635, 764, 452])

    def test_ambiguous_or_missing_source_requires_review(self):
        for pointer in (
            "/body/DocFragment[1]/body/h1/text().0",  # non-linear nav
            "/body/DocFragment[5]/body/h1/text().0",
            "/body/DocFragment[2]/body/p[1].0",  # element offset
            "/body/DocFragment[2]/body/p[1]/text().0",  # which sibling?
            "/body/DocFragment[2]/body/p[1]/em/text().3",  # end of sea
            "/body/DocFragment[2]/body/p[3]/text().199",  # end of chapter
            "/body/DocFragment[2]/body/p[1]/em/text().-1",
            "/body/DocFragment[2]/body/p[1]/em/text().999",
            "0.5",
        ):
            with self.subTest(pointer=pointer), self.assertRaises(ValueError):
                compat.locate(compat.SAMPLE, pointer)

    def test_normalization_drift_stops_mapping(self):
        with TemporaryDirectory() as temp:
            changed = Path(temp) / "changed.epub"
            with ZipFile(compat.SAMPLE) as src, ZipFile(changed, "w") as dst:
                for name in src.namelist():
                    data = src.read(name).replace(b"At half", b"At  half")
                    dst.writestr(name, data)
            with self.assertRaisesRegex(ValueError, "normalization"):
                compat.Chapter(changed, 0)
            # A different chapter can still be replayed independently.
            self.assertEqual(compat.Chapter(changed, 1).fragment, 3)


if __name__ == "__main__":
    unittest.main()
