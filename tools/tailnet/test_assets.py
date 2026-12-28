"""Offline Web snapshot tests, including the ordinary build when available."""

import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import assets


ROOT = Path(__file__).resolve().parents[2]
WEB = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "web"
RUNTIME = set("""
    books.mjs cache.mjs coast.svg dictionary.css dictionary.mjs font-license.txt
    index.html library.css library.mjs mark.svg notes.mjs position.mjs preferences.mjs
    reader.css reader.js sinopia_web.js sinopia_web_bg.wasm statistics.css
    statistics.mjs sync.mjs the-tide-clock.epub the-tide-clock.txt
""".split())


class WebAssets(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.web = self.root / "build"
        self.web.mkdir()
        self.dest = self.root / "stage"
        self.dest.mkdir()
        for name in RUNTIME:
            (self.web / name).write_bytes(name.encode())

    def check_snapshot(self, web, names):
        files = assets.stage(web, Path(os.path.relpath(self.dest)))
        self.assertEqual(set(files), {"/"} | {"/" + name for name in names})
        self.assertEqual(files["/"], files["/index.html"])
        self.assertEqual({p.name for p in self.dest.iterdir()}, names)
        for name in names:
            source = web / name
            target = files["/" + name]
            self.assertIsInstance(target, Path)
            self.assertTrue(target.is_absolute())
            self.assertEqual(target.parent, self.dest.resolve())
            self.assertTrue(target.is_file())
            self.assertFalse(target.is_symlink())
            self.assertFalse(target.samefile(source))
            self.assertEqual(target.read_bytes(), source.read_bytes())
        return files

    @unittest.skipUnless(WEB.is_dir(), "run platforms/web/build.sh to exercise the real Web build")
    def test_ordinary_web_build(self):
        optional = {name for name in ("shelf.mjs", "shelf.css") if (WEB / name).exists()}
        if b"offline.js" in (WEB / "library.mjs").read_bytes():
            optional.add("offline.js")
        files = self.check_snapshot(WEB, RUNTIME | optional)
        with files["/sinopia_web_bg.wasm"].open("rb") as wasm:
            self.assertEqual(wasm.read(4), b"\0asm")
        for suffix in ("txt", "epub"):
            name = f"the-tide-clock.{suffix}"
            self.assertEqual(files["/" + name].read_bytes(), (ROOT / "examples" / name).read_bytes())

    def test_snapshot_excludes_private_and_stale_files_and_survives_edits(self):
        for name in (
            ".env", "credentials.json", "books.db", "book.position", "book.statistics",
            "private.epub", "debug.mjs", "index.html.bak", "reader.js.map", "shelf.json",
            "opds.xml", "other.css", "unused.wasm", "offline.js",
        ):
            (self.web / name).write_bytes(b"private")
        (self.web / "books").mkdir()
        (self.web / "books" / "0001.epub").write_bytes(b"private")
        (self.web / "unused.js").symlink_to(self.web / ".env")
        files = self.check_snapshot(self.web, RUNTIME)
        (self.web / "index.html").write_bytes(b"changed")
        self.assertEqual(files["/"].read_bytes(), b"index.html")

    def test_each_required_file_must_exist(self):
        for name in RUNTIME:
            source = self.web / name
            source.unlink()
            with self.subTest(name=name), TemporaryDirectory() as dest:
                with self.assertRaises((ValueError, FileNotFoundError)):
                    assets.stage(self.web, Path(dest))
            source.write_bytes(name.encode())

    def test_shelf_module_can_ship_without_stylesheet(self):
        (self.web / "reader.js").write_text("import './shelf.mjs';")
        (self.web / "shelf.mjs").write_text("export const shelf = true;")
        self.check_snapshot(self.web, RUNTIME | {"shelf.mjs"})

    def test_worker_must_be_present_and_have_all_dependencies_when_referenced(self):
        (self.web / "library.mjs").write_text("new URL('offline.js', import.meta.url)")
        with TemporaryDirectory() as dest, self.assertRaises(FileNotFoundError):
            assets.stage(self.web, Path(dest))
        (self.web / "offline.js").write_text("const assets = ['shelf.mjs'];")
        with TemporaryDirectory() as dest, self.assertRaisesRegex(ValueError, "shelf.mjs"):
            assets.stage(self.web, Path(dest))
        (self.web / "shelf.mjs").write_text("export const shelf = true;")
        self.check_snapshot(self.web, RUNTIME | {"shelf.mjs", "offline.js"})

    def test_present_shelf_files_are_included_even_before_integration(self):
        for name in ("shelf.mjs", "shelf.css"):
            (self.web / name).write_text("/* ready */")
        self.check_snapshot(self.web, RUNTIME | {"shelf.mjs", "shelf.css"})

    def test_missing_referenced_shelf_assets_fail_even_across_copy_boundaries(self):
        for source, reference, missing in [
            ("reader.js", b"import './shelf.mjs';", "shelf.mjs"),
            ("index.html", b'<link rel="stylesheet" href="shelf.css">', "shelf.css"),
            ("library.mjs", b"import('./shelf.mjs')", "shelf.mjs"),
            ("reader.css", b"@import url(shelf.css);", "shelf.css"),
            ("shelf.mjs", b"new URL('./shelf.css', import.meta.url)", "shelf.css"),
        ]:
            path = self.web / source
            padding = assets._CHUNK - reference.index(missing.encode()) - 2
            path.write_bytes(b" " * padding + reference)
            with self.subTest(source=source), TemporaryDirectory() as dest:
                with self.assertRaisesRegex(ValueError, missing):
                    assets.stage(self.web, Path(dest))
            if source in RUNTIME:
                path.write_bytes(source.encode())
            else:
                path.unlink()

    def test_links_and_non_regular_or_empty_inputs_fail(self):
        private = self.root / "private"
        private.write_text("secret")
        for name in ("index.html", "shelf.mjs", "shelf.css"):
            path = self.web / name
            path.unlink(missing_ok=True)
            for kind in ("symlink", "broken", "hardlink", "empty", "directory", "fifo"):
                if kind == "fifo" and not hasattr(os, "mkfifo"):
                    continue
                with self.subTest(name=name, kind=kind), TemporaryDirectory() as dest:
                    if kind == "symlink":
                        path.symlink_to(private)
                    elif kind == "broken":
                        path.symlink_to(self.root / "missing")
                    elif kind == "hardlink":
                        path.hardlink_to(private)
                    elif kind == "empty":
                        path.touch()
                    elif kind == "directory":
                        path.mkdir()
                    else:
                        os.mkfifo(path)
                    with self.assertRaises((ValueError, OSError)):
                        assets.stage(self.web, Path(dest))
                    self.assertFalse((Path(dest) / name).exists())
                    if kind == "directory":
                        path.rmdir()
                    else:
                        path.unlink()
            if name in RUNTIME:
                path.write_bytes(name.encode())

    def test_reject_linked_roots_and_never_overwrite_a_destination(self):
        linked = self.root / "linked"
        linked.symlink_to(self.web, target_is_directory=True)
        with self.assertRaises((ValueError, OSError)):
            assets.stage(linked, self.dest)
        linked.unlink()
        linked.symlink_to(self.dest, target_is_directory=True)
        with self.assertRaises((ValueError, OSError)):
            assets.stage(self.web, linked)
        private = self.root / "private"
        private.write_text("secret")
        (self.dest / "index.html").symlink_to(private)
        with self.assertRaises(FileExistsError):
            assets.stage(self.web, self.dest)
        self.assertEqual(private.read_text(), "secret")

    def test_replacement_between_input_check_and_open_is_rejected(self):
        replacement = self.root / "private"
        replacement.write_bytes(b"private")
        open_input = assets._open_input

        def replace_then_open(path, flags):
            if Path(path).name == "reader.js":
                replacement.replace(path)
            return open_input(path, flags)

        with patch.object(assets, "_open_input", replace_then_open):
            with self.assertRaisesRegex(ValueError, "changed"):
                assets.stage(self.web, self.dest)
        self.assertFalse((self.dest / "reader.js").exists())
