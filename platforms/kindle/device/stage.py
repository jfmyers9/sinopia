"""Build a fresh local extension tree, without installing anything on a device."""
import argparse
from pathlib import Path
import re
import shlex
import shutil


HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]


def absolute(value):
    if not value.startswith("/") or "\n" in value or "\r" in value:
        raise argparse.ArgumentTypeError("use an absolute path on the Kindle")
    return value


def stage_reader(reader, output):
    with reader.open("rb") as file:
        header = file.read(52)
    if (len(header) != 52 or header[:6] != b"\x7fELF\x01\x01"
            or header[18:20] != b"\x28\x00" or header[16:18] not in (b"\x02\0", b"\x03\0")):
        raise ValueError("expected a little-endian ARM32 ELF executable")

    # Never overlay an existing package, even an empty directory.
    output.mkdir()
    package = output / "extensions/sinopia"
    package.mkdir(parents=True)
    for name in ("books", "state"):
        (package / name).mkdir()
    shutil.copyfile(REPO / "LICENSE", package / "LICENSE")
    shutil.copyfile(REPO / "crates/sinopia-fonts/fonts/LICENSE", package / "LICENSE-fonts")
    binary = package / "kindle_device"
    shutil.copyfile(reader, binary)
    binary.chmod(0o755)
    return package


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reader", type=Path, help="ARM32 kindle_device executable")
    parser.add_argument("output", type=Path, help="new staging directory on this computer")
    parser.add_argument("profile", choices=["pw5", "pw6"])
    parser.add_argument("--fbink", type=absolute, required=True)
    parser.add_argument("--input", required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--runner", type=absolute,
                      help="foreground runner that isolates input and restores the system UI")
    mode.add_argument("--isolated", action="store_true",
                      help="the existing launcher already provides an exclusive session")
    args = parser.parse_args()
    if not re.fullmatch(r"/dev/input/event[0-9]+", args.input):
        parser.error("supply the verified touchscreen event path")
    try:
        package = stage_reader(args.reader, args.output)
    except ValueError as error:
        parser.error(str(error))
    for name in ("menu.json", "config.xml"):
        shutil.copyfile(HERE / name, package / name)
    runner = shlex.quote(args.runner) + " " if args.runner else ""
    launch = package / "launch.sh"
    launch.write_text(f"""#!/bin/sh
set -eu
cd "$(dirname "$0")"
base=$(pwd)
mkdir "$base/.running" || exit 1
trap 'rmdir "$base/.running"' EXIT
{runner}"$base/kindle_device" {args.profile} "$base/books" "$base/state" {shlex.quote(args.fbink)} {args.input}
""", encoding="utf-8")
    launch.chmod(0o755)
    print(package)


if __name__ == "__main__":
    main()
