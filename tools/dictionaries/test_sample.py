"""Offline checks for the sample command and Sinopia's StarDict subset."""

from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

if __package__:
    from . import sample
else:
    import sample


NAMES = {
    f"{stem}.{extension}"
    for stem in ("dictionary", "dictionary2")
    for extension in ("ifo", "idx", "dict")
}


class SampleTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def command(self, output, *, success=True):
        result = subprocess.run(
            [sys.executable, "-B", Path(sample.__file__).resolve(), output],
            cwd=self.root,
            capture_output=True,
            text=True,
            timeout=10,
        )
        self.assertEqual(result.returncode == 0, success, result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def decode(self, stem, title):
        info = (self.root / f"{stem}.ifo").read_bytes()
        index = (self.root / f"{stem}.idx").read_bytes()
        data = (self.root / f"{stem}.dict").read_bytes()
        self.assertNotIn(b"\r", info)
        lines = info.decode("utf-8").splitlines()
        self.assertEqual(lines[:2], ["StarDict's dict ifo file", "version=3.0.0"])
        fields = dict(line.split("=", 1) for line in lines[1:])
        self.assertEqual(fields["bookname"], title)
        self.assertEqual(fields["author"], "Sinopia contributors")
        self.assertEqual(fields["sametypesequence"], "m")
        self.assertEqual(fields["idxoffsetbits"], "32")
        self.assertEqual(int(fields["idxfilesize"]), len(index))

        entries = {}
        cursor = offset = 0
        previous = (b"", b"")
        for _ in range(int(fields["wordcount"])):
            end = index.index(0, cursor)
            word = index[cursor:end]
            self.assertTrue(0 < len(word) <= 255)
            order = (word.lower(), word)
            self.assertGreater(order, previous)
            previous = order
            cursor = end + 1
            self.assertLessEqual(cursor + 8, len(index))
            start = int.from_bytes(index[cursor:cursor + 4], "big")
            size = int.from_bytes(index[cursor + 4:cursor + 8], "big")
            cursor += 8
            self.assertEqual(start, offset)
            self.assertTrue(0 < size <= 8192)
            offset += size
            self.assertLessEqual(offset, len(data))
            text = data[start:offset].decode("utf-8")
            self.assertTrue(text.strip())
            self.assertNotIn("\0", text)
            entries[word.decode("utf-8")] = text
        self.assertEqual(cursor, len(index))
        self.assertEqual(offset, len(data))
        return entries

    def test_original_entries_and_exact_utf8_offsets(self):
        self.command(self.root)
        first = self.decode("dictionary", "Tide Clock Words")
        second = self.decode("dictionary2", "Harbour Notes")
        self.assertEqual(first, sample.WORDS)
        self.assertEqual(second, sample.NOTES)
        for word in ("the", "harbour", "bell", "tide"):
            self.assertNotEqual(first[word], second[word])
        self.assertIn("school", first["école"])
        self.assertIn("bookmark", first["reader's"])
        self.assertNotIn("ÉCOLE", first)
        self.assertNotIn("Reader’s", first)
        self.assertIn("ladder", second.keys() - first.keys())

    def test_repeatable_in_new_and_existing_directories(self):
        other = self.root / "nested" / "sample books"
        self.command(other)
        names = {path.name for path in other.iterdir()}
        self.assertEqual(names, NAMES)
        keep = self.root / "reader.position"
        keep.write_bytes(b"2:1:439")
        self.command(self.root)
        self.assertEqual(keep.read_bytes(), b"2:1:439")
        for name in NAMES:
            self.assertEqual((other / name).read_bytes(), (self.root / name).read_bytes())
        self.command(other, success=False)
        for name in NAMES:
            self.assertEqual((other / name).read_bytes(), (self.root / name).read_bytes())

    def test_each_existing_target_blocks_both_sets_before_writing(self):
        for name in NAMES:
            with self.subTest(name=name):
                directory = self.root / name
                directory.mkdir()
                existing = directory / name
                existing.write_bytes(b"my original dictionary")
                with self.assertRaises(FileExistsError):
                    sample.generate(directory)
                self.assertEqual(list(directory.iterdir()), [existing])
                self.assertEqual(existing.read_bytes(), b"my original dictionary")

    def test_refuses_file_directory_and_symlink_conflicts(self):
        existing = self.root / "existing"
        existing.write_bytes(b"keep")
        self.command(existing, success=False)
        self.assertEqual(existing.read_bytes(), b"keep")
        directory = self.root / "dictionary2.ifo"
        directory.mkdir()
        self.command(self.root, success=False)
        self.assertEqual(set(self.root.iterdir()), {existing, directory})
        link = self.root / "link"
        try:
            link.symlink_to(directory, target_is_directory=True)
        except (OSError, NotImplementedError):
            self.skipTest("symlink creation unavailable")
        self.command(link, success=False)
        self.assertEqual(list(directory.iterdir()), [])
        dangling = directory / "dictionary2.idx"
        dangling.symlink_to(self.root / "missing")
        self.command(directory, success=False)
        self.assertTrue(dangling.is_symlink())
        self.assertEqual(list(directory.iterdir()), [dangling])
        self.assertFalse((self.root / "missing").exists())

    def test_late_collision_preserves_another_writer_and_rolls_back_own_files(self):
        real_open = Path.open
        last = self.root / "dictionary2.ifo"

        def race(path, mode):
            if path == last:
                with real_open(path, "xb") as stream:
                    stream.write(b"another writer")
            return real_open(path, mode)

        with patch.object(Path, "open", race), self.assertRaises(FileExistsError):
            sample.generate(self.root)
        self.assertEqual(list(self.root.iterdir()), [last])
        self.assertEqual(last.read_bytes(), b"another writer")


if __name__ == "__main__":
    unittest.main()
