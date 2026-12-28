#!/usr/bin/env python3
"""Check declared Cargo edges, including inactive features, without fetching crates."""

import json
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
WORKSPACES = (".", "platforms/esp32/firmware", "tools/koreader", "tools/koreader/kosync")

# Direct local production dependencies. Cargo reports the package name even
# for renamed dependencies (e.g. tinyzip). Build scripts get no local edges.
LOCAL = {
    "sinopia-tinyzip": set(),
    "sinopia-fonts": set(),
    "sinopia-core": {"sinopia-tinyzip"},
    "sinopia-reader": {"sinopia-core"},
    "sinopia-statistics": {"sinopia-core"},
    "sinopia-storage": {"sinopia-core", "sinopia-tinyzip"},
    "sinopia-device": {"sinopia-core", "sinopia-fonts", "sinopia-statistics", "sinopia-storage"},
    "sinopia-appkit": set(),
    "sinopia": {"sinopia-device", "sinopia-appkit", "sinopia-core", "sinopia-fonts", "sinopia-reader", "sinopia-statistics", "sinopia-storage", "sinopia-kosync"},
    "sinopia-web": {"sinopia-core", "sinopia-fonts", "sinopia-reader", "sinopia-statistics", "sinopia-storage"},
    "sinopia-esp32": {"sinopia-core", "sinopia-fonts", "sinopia-reader", "sinopia-storage", "sinopia-device"},
    "sinopia-kindle": {"sinopia-kosync", "sinopia-core", "sinopia-reader", "sinopia-storage", "sinopia-device"},
    "sinopia-s3": {"sinopia-core", "sinopia-esp32", "sinopia-kosync"},
    "sinopia-probe": {"sinopia-core"},
    "sinopia-kosync": {"sinopia-core", "sinopia-reader"},
}

DEV = {
    "sinopia": {"sinopia-device", "sinopia-esp32", "sinopia-kindle", "sinopia-kosync"},
    "sinopia-kindle": {"sinopia-fonts"},
    "sinopia-kosync": {"sinopia-device", "sinopia-esp32", "sinopia-fonts", "sinopia-kindle", "sinopia-storage"},
}

# Review new external dependencies of shared and portable crates, even optional or
# target-specific ones that the bare-metal CI configuration wouldn't see.
EXTERNAL = {
    "sinopia-tinyzip": set(),
    "sinopia-fonts": set(),
    "sinopia-core": {"ab_glyph", "crc32fast", "miniz_oxide", "percent-encoding",
                     "unicode-segmentation", "unicode-normalization", "xmlparser"},
    "sinopia-reader": {"xmlparser"},
    "sinopia-statistics": {"crc32fast"},
    "sinopia-storage": {"wasm-bindgen"},
    "sinopia-device": {"png", "zune-jpeg"},
    "sinopia-esp32": {"crc32fast", "zune-jpeg", "png", "qrcodegen-no-heap"},
    "sinopia-kindle": {"ureq", "base64"},
}


def packages():
    for workspace in WORKSPACES:
        manifest = ROOT / workspace / "Cargo.toml"
        output = subprocess.check_output([
            "cargo", "metadata", "--format-version", "1", "--no-deps", "--locked",
            "--manifest-path", manifest,
        ], cwd=ROOT)
        yield from json.loads(output)["packages"]


def check_package(package, paths):
    name = package["name"]
    if name not in LOCAL:
        yield f"{name}: classify this package in tools/check_architecture.py"
        return

    # These packages ship with a portable base. Adding a default feature
    # can silently turn on services even when the thumb build still passes.
    if name in EXTERNAL and name != "sinopia-tinyzip" and package["features"].get("default"):
        yield f"{name}: keep features opt-in"

    allowed = {"normal": LOCAL[name], "dev": DEV.get(name, set())}
    for dep in package["dependencies"]:
        target = dep["name"]
        if name == "sinopia-esp32" and target == "qrcodegen-no-heap":
            if not dep.get("optional") or dep.get("uses_default_features", True):
                yield "sinopia-esp32: keep QR rendering optional and no_std"
        if name in ("sinopia-esp32", "sinopia-device") and target in ("zune-jpeg", "png"):
            if not dep.get("optional") or dep.get("uses_default_features", True):
                yield f"{name}: keep cover decoding optional without SIMD or std defaults"
        if name == "sinopia-core" and target == "unicode-normalization":
            if not dep.get("optional") or dep.get("uses_default_features", True):
                yield "sinopia-core: keep Unicode Find optional and no_std"
        if name == "sinopia-reader" and target == "xmlparser":
            if not dep.get("optional") or dep.get("uses_default_features", True):
                yield "sinopia-reader: keep OPDS Atom parsing opt-in and no_std"
        if name == "sinopia-kindle" and target in ("sinopia-kosync", "ureq", "base64"):
            if not dep.get("optional") or (target != "sinopia-kosync" and dep.get("uses_default_features", True)):
                yield "sinopia-kindle: keep BookOrbit transport opt-in and disable external defaults"
        if name == "sinopia-s3" and target == "sinopia-kosync":
            if not dep.get("optional") or package["features"].get("default"):
                yield "sinopia-s3: keep the BookOrbit adapter opt-in"
        kind = dep["kind"] or "normal"
        if name == "sinopia" and target in ("sinopia-device", "arboard", "ab_glyph", "png", "zune-jpeg", "unicode-segmentation") and kind == "normal":
            if not dep.get("optional"):
                yield f"sinopia: keep {target} optional behind window"
        if name == "sinopia" and target == "resvg":
            if not dep.get("optional") or dep.get("uses_default_features", True):
                yield "sinopia: keep SVG optional without system fonts or external raster loaders"
        if name == "sinopia" and target == "sinopia-appkit":
            if not dep.get("optional") or dep.get("target") != 'cfg(target_os = "macos")':
                yield "sinopia: keep AppKit optional and macOS-only"
        if name == "sinopia" and target == "sinopia-kosync" and kind == "normal":
            if not dep.get("optional"):
                yield "sinopia: keep sinopia-kosync optional behind networking"
        edge = f"{name} -> {target} ({kind})"
        if name in ("sinopia-esp32", "sinopia-kindle") and target == "sinopia-reader":
            if dep["features"]:
                yield f"{edge}: keep service features out of the base adapter"
        if name == "sinopia-storage" and target in ("sinopia-tinyzip", "wasm-bindgen"):
            if not dep["optional"]:
                yield f"{edge}: host backends must be optional"
        if dep.get("path"):
            if paths.get(target) != Path(dep["path"]).resolve():
                yield f"{edge}: unclassified local path {dep['path']}"
            if target not in allowed.get(kind, set()):
                yield f"{edge}: forbidden dependency"
        elif target in LOCAL or target.startswith("sinopia-"):
            yield f"{edge}: use a reviewed local path dependency"
        elif name == "sinopia-kindle" and target == "evdev":
            if (kind != "dev" or dep.get("uses_default_features", True)
                    or dep.get("target") != 'cfg(all(target_os = "linux", target_arch = "arm"))'):
                yield f"{edge}: evdev belongs only in the ARM Linux device example"
        elif name == "sinopia-esp32" and target == "allocation-counter":
            if kind != "dev" or dep.get("target") != 'cfg(not(target_os = "espidf"))':
                yield f"{edge}: allocation counting belongs only in host tests"
        elif name in EXTERNAL and target not in EXTERNAL[name]:
            yield f"{edge}: unreviewed external dependency of a shared or portable package"


# Catch literal compile-time inputs that would bypass Cargo (e.g. a shared
# crate embedding a font from desktop). This isn't a Rust macro parser.
INCLUDE = re.compile(r'\binclude(?:_bytes|_str)?!\s*\(\s*"([^"]+)"')


def check_includes(source, text):
    for match in INCLUDE.finditer(text):
        path = (source.parent / match[1]).resolve()
        if path.is_relative_to(ROOT / "platforms"):
            host = path.relative_to(ROOT / "platforms").parts[0]
            if not source.is_relative_to(ROOT / "platforms" / host):
                line = text.count("\n", 0, match.start()) + 1
                yield f"{source.relative_to(ROOT)}:{line}: embeds {host} input {match[1]}"


def main():
    members = list(packages())
    paths = {p["name"]: Path(p["manifest_path"]).parent.resolve() for p in members}
    errors = []
    if len(paths) != len(members):
        errors.append("Local package names must be unique across workspaces")
    for package in members:
        errors.extend(check_package(package, paths))
    tracked = subprocess.check_output(
        ["git", "ls-files", "-z", "*.rs", "*/Cargo.toml"], cwd=ROOT, text=True
    )
    for file in tracked.split("\0"):
        if not file or not (ROOT / file).is_file():
            continue
        path = ROOT / file
        if path.name == "Cargo.toml":
            if path.parent not in paths.values():
                errors.append(f"{file}: not covered by a checked workspace")
        else:
            errors.extend(check_includes(path, path.read_text(encoding="utf-8")))
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"Checked {len(members)} packages in {len(WORKSPACES)} Cargo workspaces.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
