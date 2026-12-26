#!/usr/bin/env python3
"""Build and check a local ad hoc signed Sinopia.app on macOS."""

import json
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]


def build_reader():
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=ROOT
    ))
    version = next(p["version"] for p in metadata["packages"] if p["name"] == "sinopia")
    # Use the compiler's actual output path, including any Cargo target directory.
    output = subprocess.check_output([
        "cargo", "build", "--locked", "--release", "-p", "sinopia", "--bin", "sinopia",
        "--message-format=json-render-diagnostics",
    ], cwd=ROOT)
    for line in output.splitlines():
        message = json.loads(line)
        if message.get("executable") and message["target"]["name"] == "sinopia":
            return Path(message["executable"]), version
    raise RuntimeError("Cargo did not report the Sinopia executable")


def build_icon(work, destination):
    icons = work / "Sinopia.iconset"
    icons.mkdir()
    for points in (16, 32, 128, 256, 512):
        for scale, suffix in ((1, ""), (2, "@2x")):
            name = f"icon_{points}x{points}{suffix}.png"
            subprocess.run([
                "sips", "-s", "format", "png", "--resampleWidth", str(points * scale),
                HERE / "Sinopia.svg", "--out", icons / name,
            ], check=True, stdout=subprocess.DEVNULL)
    subprocess.run(["iconutil", "-c", "icns", icons, "-o", destination], check=True)


def verify(app, version):
    contents = app / "Contents"
    info = plistlib.loads((contents / "Info.plist").read_bytes())
    if info["CFBundlePackageType"] != "APPL" or info["CFBundleShortVersionString"] != version:
        raise RuntimeError("Invalid application metadata")
    supported = {
        (extension, uti)
        for doc in info["CFBundleDocumentTypes"] if doc["CFBundleTypeRole"] == "Viewer"
        for extension in doc["CFBundleTypeExtensions"] for uti in doc["LSItemContentTypes"]
    }
    if supported != {("epub", "org.idpf.epub-container"), ("txt", "public.plain-text")}:
        raise RuntimeError("Unexpected document associations")
    icon = contents / "Resources" / info["CFBundleIconFile"]
    with icon.open("rb") as stream:
        if stream.read(4) != b"icns":
            raise RuntimeError("Invalid application icon")
    subprocess.run(["codesign", "--verify", "--strict", "--verbose", app], check=True)
    binary = contents / "MacOS" / info["CFBundleExecutable"]
    help_text = subprocess.check_output([binary, "--help"], text=True)
    if "Sinopia desktop reader" not in help_text:
        raise RuntimeError("Unexpected bundled executable")


def main():
    if sys.platform != "darwin":
        raise SystemExit("Sinopia.app packaging requires macOS and the Command Line Tools.")
    binary, version = build_reader()
    info = plistlib.loads((HERE / "Info.plist").read_bytes())
    info["CFBundleVersion"] = info["CFBundleShortVersionString"] = version
    destination = binary.with_name("Sinopia.app")
    # Build and sign a copy. Never modify the Cargo executable or mix old
    # bundle resources into a new signature.
    with tempfile.TemporaryDirectory(dir=binary.parent) as temp:
        work = Path(temp)
        app = work / destination.name
        contents = app / "Contents"
        resources = contents / "Resources"
        resources.mkdir(parents=True)
        (contents / "MacOS").mkdir()
        shutil.copy(binary, contents / "MacOS" / info["CFBundleExecutable"])
        shutil.copyfile(HERE.parent / "LICENSE", resources / "LICENSE.txt")
        shutil.copyfile(ROOT / "crates/sinopia-fonts/fonts/LICENSE", resources / "Fonts.txt")
        (contents / "Info.plist").write_bytes(plistlib.dumps(info))
        shutil.copyfile(ROOT / "examples/the-tide-clock.epub", resources / "The Tide Clock.epub")
        build_icon(work, resources / info["CFBundleIconFile"])
        subprocess.run(["codesign", "--force", "--sign", "-", app], check=True)
        verify(app, version)
        backup = work / "previous.app"
        if destination.is_symlink():
            raise RuntimeError(f"Refusing to replace link at {destination}")
        if destination.exists():
            previous = plistlib.loads((destination / "Contents/Info.plist").read_bytes())
            if previous["CFBundleIdentifier"] != info["CFBundleIdentifier"]:
                raise RuntimeError(f"Refusing to replace {destination}")
            destination.rename(backup)
        try:
            app.rename(destination)
        except OSError:
            if backup.exists():
                backup.rename(destination)
            raise
    print(destination)


if __name__ == "__main__":
    main()
