"""Verify cold restart on one disposable 16 MiB Espressif QEMU image.

In platforms/esp32/firmware with qemu-system-xtensa on PATH, run
    cargo +esp build --locked --release --features x4-persistent
    python3 -B qemu_persistent.py
    python3 -B qemu_persistent.py --check-guard

Uses the build's private ESP-IDF 5.5.5 tools. No external image or device
arguments. Only the host prepares FAT, once, before starting either process.
"""

import argparse
from pathlib import Path
import re
import subprocess
import tempfile
import time
from zipfile import ZipFile

from qemu import BUILD, FIRMWARE

OFFSET = 0x310000
SIZE = 1024 * 1024


def make_image(work):
    envs = list(FIRMWARE.glob(".embuild/espressif/python_env/idf5.5_*/bin/python"))
    if len(envs) != 1 or not (BUILD / "sinopia-s3").is_file():
        raise SystemExit("Build the x4-persistent release with local IDF 5.5 first")
    python = envs[0]
    components = FIRMWARE / ".embuild/espressif/esp-idf/v5.5.5/components"
    partitions = components / "partition_table"
    tool = [python, "-m", "esptool", "--chip", "esp32s3"]
    flash = ["--flash_size", "16MB", "--flash_mode", "dio", "--flash_freq", "80m"]

    def run(*args):
        subprocess.run(args, cwd=work, check=True)

    source = FIRMWARE.parents[2] / "examples/the-tide-clock.epub"
    media = work / "media"
    books = media / "Books"
    books.mkdir(parents=True)
    (media / "SINOPIA.TST").write_bytes(b"sinopia-x4-test\n")
    (work / "stamp.bin").write_bytes(b"x4-qemu\n")
    # Distinct metadata and text, with the canonical test book second in
    # FAT directory order. Restart must find the saved ID, not the first row.
    with ZipFile(source) as src, ZipFile(books / "A.EPUB", "w") as dest:
        for entry in src.infolist():
            data = src.read(entry).replace(b"The Tide Clock", b"Another Tide Clock")
            dest.writestr(entry, data)
    (books / "B.EPUB").write_bytes(source.read_bytes())
    run(python, components / "fatfs/wl_fatfsgen.py", "media",
        "--output_file", "media.bin", "--partition_size", str(SIZE),
        "--sector_size", "4096", "--long_name_support", "--use_default_datetime")
    run(python, partitions / "gen_esp32part.py", "--flash-size", "16MB",
        FIRMWARE / "qemu-persistent.csv", "table.bin")
    run(*tool, "elf2image", *flash, "-o", "app.bin", BUILD / "sinopia-s3")
    run(python, partitions / "check_sizes.py", "--offset", "0x8000",
        "partition", "--type", "app", "--subtype", "factory", "table.bin", "app.bin")
    run(*tool, "merge_bin", *flash, "--fill-flash-size", "16MB", "-o", "flash.bin",
        "0x0", BUILD / "bootloader.bin", "0x8000", "table.bin", "0x10000", "app.bin",
        hex(OFFSET), "media.bin", hex(OFFSET + SIZE), "stamp.bin")


def run_qemu(work, number):
    log = work / f"boot-{number}.log"
    log.touch()
    command = [
        "qemu-system-xtensa", "-M", "esp32s3", "-m", "8M",
        "-global", "driver=ssi_psram,property=is_octal,value=true",
        "-drive", "file=flash.bin,if=mtd,format=raw",
        "-nographic", "-monitor", "none", "-serial", f"file:{log.name}",
    ]
    with subprocess.Popen(command, cwd=work) as process:
        try:
            deadline = time.monotonic() + 90
            while process.poll() is None and time.monotonic() < deadline:
                time.sleep(0.1)
                lines = log.read_text(errors="replace").split("\n")[:-1]
                if any(line.startswith(("SINOPIA PASS ", "SINOPIA FAIL ")) for line in lines):
                    break
        finally:
            process.terminate()
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()
    return log.read_text(errors="replace").splitlines()


def check_guard(work):
    # Start from a pristine slot. Even mounting wear levelling before the
    # marker check may change the initial metadata on first access.
    image = work / "flash.bin"
    with image.open("r+b") as flash:
        flash.seek(OFFSET)
        before = flash.read(SIZE)
        if flash.read(8) != b"x4-qemu\n":
            raise SystemExit("Missing fixture stamp")
        flash.seek(OFFSET + SIZE)
        flash.write(b"bad-tag\n")
    lines = run_qemu(work, "guard")
    if [line for line in lines if line.startswith("SINOPIA ")] != [
        "SINOPIA esp32s3 psram_bytes=8388608",
        "SINOPIA FAIL missing virtual media marker",
    ]:
        raise SystemExit("Expected marker rejection\n" + "\n".join(lines[-50:]))
    with image.open("rb") as flash:
        flash.seek(OFFSET)
        if flash.read(SIZE) != before:
            raise SystemExit("Rejected virtual media was modified")
    print("X4 guard PASS, rejected bad stamp and preserved the entire FAT partition")


def boot(work, number):
    lines = run_qemu(work, number)
    for line in lines:
        if line.startswith(("SINOPIA ", "PERSIST ", "MEM ", "SD ", "BOOK ", "SHELF ", "INSPECT ", "LIGHT ")):
            print(line, flush=True)
    if [row for row in lines if row.startswith("LIGHT ")] != ["LIGHT brightness=35 warmth=70"]:
        raise RuntimeError("missing persisted light levels")
    inspections = [line for line in lines if line.startswith("INSPECT ")]
    if inspections != (["INSPECT books=2 state=absent"] if number == 1 else []):
        raise SystemExit(f"Unexpected inspection on boot {number}\n" + "\n".join(lines[-50:]))
    shelves = [line for line in lines if line.startswith("SHELF ")]
    if len(shelves) != (1 if number == 1 else 0) or (shelves and not re.fullmatch(
        r"SHELF books=2 focus=0 sessions=0 turns=0 crc32=[a-f0-9]{8}", shelves[0]
    )):
        raise SystemExit(f"Unexpected initial shelf on boot {number}\n" + "\n".join(lines[-50:]))
    traces = [line for line in lines if line.startswith("PERSIST ")]
    expected = (f"PERSIST boot={number} id=9ad7e5a436520384 chapter=1 "
                r"byte=628 size=25 turns=2 crc32=([a-f0-9]{8})")
    match = re.fullmatch(expected, traces[0]) if len(traces) == 1 else None
    results = [line for line in lines if line.startswith("SINOPIA ")]
    if not match or results != [
        "SINOPIA esp32s3 psram_bytes=8388608", f"SINOPIA PASS crc32={match[1]}"
    ] or any(line.startswith("SD ") for line in lines):
        raise SystemExit(f"Boot {number} did not complete as expected\n" + "\n".join(lines[-50:]))
    # Sleep is the final probe on the reader task. The outer baseline and
    # released samples belong to app_main and cannot catch a reader overflow.
    stack = [int(value) for value in re.findall(
        r"^MEM stage=sleep pool=internal .*stack_min_free=([0-9]+)$",
        "\n".join(lines), re.MULTILINE
    )]
    if len(stack) != 1 or stack[0] < 4096:
        raise SystemExit(f"Boot {number} lacks 4 KiB of measured reader stack headroom")
    return match[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-guard", action="store_true",
                        help="test a damaged fixture marker instead of the two reader boots")
    args = parser.parse_args()
    if not BUILD.is_dir():
        raise SystemExit("Build the x4-persistent release first")
    with tempfile.TemporaryDirectory(prefix="x4-persistent-", dir=BUILD) as scratch:
        work = Path(scratch)
        make_image(work)
        if args.check_guard:
            return check_guard(work)
        first = boot(work, 1)
        with (work / "flash.bin").open("rb") as flash:
            flash.seek(OFFSET)
            if b"2:1:628" not in flash.read(SIZE):
                raise SystemExit("Missing saved position in virtual FAT after boot 1")
        if boot(work, 2) != first:
            raise SystemExit("Restored panel pixels differ from the saved page")
        print(f"X4 persistence PASS across two QEMU boots, panel crc32={first}")


if __name__ == "__main__":
    main()
