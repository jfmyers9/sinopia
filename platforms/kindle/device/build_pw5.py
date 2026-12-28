"""Cross-compile the standalone reader and produce a new PW5 KMC zip locally."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from zipfile import ZipFile, ZIP_DEFLATED

if __package__:
    from .stage import HERE, REPO, stage_reader
else:
    from stage import HERE, REPO, stage_reader

TARGET = "armv7-unknown-linux-musleabihf"


def build():
    env = os.environ.copy()
    # Isolate cross-built C archives from the external-launcher build.
    env.setdefault("CARGO_TARGET_DIR", str(REPO / "target/pw5-arm"))
    env.setdefault("CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER", "rust-lld")
    # rustls uses ring. Its freestanding ARM assembly and C need no Kindle sysroot.
    env.setdefault("CC_armv7_unknown_linux_musleabihf", "clang")
    if "AR_armv7_unknown_linux_musleabihf" not in env:
        sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
        archiver = shutil.which("llvm-ar") or next(
            Path(sysroot).glob("lib/rustlib/*/bin/llvm-ar"), None)
        if not archiver:
            raise RuntimeError("Install llvm-ar with rustup component add llvm-tools")
        env["AR_armv7_unknown_linux_musleabihf"] = str(archiver)
    env.setdefault("CFLAGS_armv7_unknown_linux_musleabihf",
                   "-nostdlibinc -ffreestanding -U__musl__ --target=" + TARGET)
    messages = subprocess.check_output([
        "cargo", "build", "--locked", "--release", "--target", TARGET,
        "-p", "sinopia-kindle", "--features", "bookorbit", "--example", "kindle_device",
        "--message-format=json-render-diagnostics",
    ], env=env, cwd=REPO, text=True)
    for message in map(json.loads, messages.splitlines()):
        if (message["reason"] == "compiler-artifact" and message["executable"]
                and message["target"]["name"] == "kindle_device"):
            return Path(message["executable"])
    raise RuntimeError("ARM build produced no Kindle reader")


def stage(binary, root):
    package = stage_reader(binary, root)
    shutil.copyfile(REPO / "examples/the-tide-clock.epub", package / "books/The Tide Clock.epub")
    shutil.copyfile(HERE / "no-framework.sh", package / "no-framework.sh")
    shutil.copyfile(HERE / "PW5.md", package / "README.md")
    documents = root / "documents"
    documents.mkdir()
    for name, title, mode in [
        ("Sinopia Check", "Sinopia Check", "check"),
        ("Sinopia No Framework", "Sinopia (no framework)", "read"),
    ]:
        script = documents / (name + ".sh")
        script.write_text(f"""#!/bin/sh
# Name: {title}
# Author: Sinopia
# DontUseFBInk

cd /mnt/us/extensions/sinopia || exit 1
exec sh ./no-framework.sh {mode}
""", encoding="utf-8")
        script.chmod(0o755)
    return package


def pack(binary, output):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / "pw5"
        stage(binary, root)
        with ZipFile(output, "x", compression=ZIP_DEFLATED) as archive:
            for path in sorted(root.rglob("*")):
                archive.write(path, path.relative_to(root))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, nargs="?", default=REPO / "target/Sinopia-PW5.zip")
    args = parser.parse_args()
    if args.output.exists():
        parser.error("Choose a new zip path to preserve the previous build")
    pack(build(), args.output)
    print(args.output)
