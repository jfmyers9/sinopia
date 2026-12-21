"""Keep Bazel's portable and desktop registry pins aligned with Cargo."""

from pathlib import Path
import sys
import tomllib


ROOT = Path(__file__).resolve().parents[2]


def pins(name):
    with (ROOT / name).open("rb") as file:
        packages = tomllib.load(file)["package"]
    return {
        (p["name"], p["version"], p["source"], p.get("checksum"))
        for p in packages if "source" in p
    }


def main():
    cargo = pins("Cargo.lock")
    failed = False
    for lock in ("Cargo.Bazel.lock", "Cargo.desktop.lock"):
        resolved = pins(lock)
        if not resolved:
            print(f"No registry dependencies found in {lock}", file=sys.stderr)
            failed = True
        for name, version, _, _ in sorted(resolved - cargo):
            print(f"{lock} has a different pin for {name} {version} than Cargo.lock",
                  file=sys.stderr)
            failed = True
        print(f"Checked {len(resolved)} dependencies in {lock}")
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
