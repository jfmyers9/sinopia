#!/usr/bin/env python3
"""Install generated files in the checkout, or report drift without writing."""

import argparse
import difflib
import os
from pathlib import Path
import sys


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    parser.add_argument("files", nargs="+", type=Path)
    args = parser.parse_args()
    workspace = Path(os.environ["BUILD_WORKSPACE_DIRECTORY"])
    failed = False
    for src in args.files:
        rel = src.relative_to("generated")
        dest = workspace / rel
        before = dest.read_bytes() if dest.exists() else b""
        after = src.read_bytes()
        if before == after:
            continue
        if args.check:
            failed = True
            sys.stderr.writelines(difflib.unified_diff(
                before.decode().splitlines(True), after.decode().splitlines(True),
                fromfile=str(rel), tofile=str(src)))
        else:
            print(f"Updating {rel}")
            dest.write_bytes(after)
    if failed:
        sys.exit("Generated metadata differs. Run bazel run //:sync and commit the changes.")


if __name__ == "__main__":
    main()
