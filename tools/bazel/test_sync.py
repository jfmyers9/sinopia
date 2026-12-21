#!/usr/bin/env python3
"""Exercise generation, drift detection and repair outside the checkout."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import unittest


class SyncTest(unittest.TestCase):
    def test_generated_files(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            files = sorted(Path("generated").rglob("Cargo.toml"))
            module = Path("generated/crates.MODULE.bazel")
            self.assertTrue(module.is_file())
            self.assertTrue(files)
            for src in files:
                tomllib.loads(src.read_text())
                (root / src.relative_to("generated").parent).mkdir(parents=True, exist_ok=True)

            def run(*args):
                return subprocess.run(
                    [sys.executable, "tools/bazel/sync.py", *files, module, *args],
                    env={**os.environ, "BUILD_WORKSPACE_DIRECTORY": directory},
                    capture_output=True, text=True,
                )

            self.assertEqual(run().returncode, 0)
            self.assertEqual(run("--check").returncode, 0)
            manifest = root / "crates/sinopia-reader/Cargo.toml"
            manifest.write_text(manifest.read_text().replace("sinopia-core", "sinopia-web"))
            (root / module.name).write_text("# stale registry version\n")
            (root / "Cargo.toml").unlink()
            check = run("--check")
            self.assertNotEqual(check.returncode, 0)
            self.assertIn("sinopia-web", check.stderr)
            self.assertIn("stale registry version", check.stderr)
            self.assertFalse((root / "Cargo.toml").exists())
            self.assertEqual(run().returncode, 0)
            self.assertEqual(run("--check").returncode, 0)


if __name__ == "__main__":
    unittest.main()
