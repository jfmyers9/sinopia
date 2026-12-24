"""Verify cold restart on one disposable 16 MiB Espressif QEMU image.

In platforms/esp32/firmware with qemu-system-xtensa on PATH, run
    cargo +esp build --locked --release --features x4-persistent
    python3 -B qemu_persistent.py

Uses the build's private ESP-IDF 5.5.5 tools. No external image or device
arguments. Only the host prepares FAT, once, before starting either process.
"""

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


def boot(work, number):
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
    lines = log.read_text(errors="replace").splitlines()
    for line in lines:
        if line.startswith(("SINOPIA ", "PERSIST ", "MEM ", "SD ", "BOOK ")):
            print(line, flush=True)
    traces = [line for line in lines if line.startswith("PERSIST ")]
    expected = (f"PERSIST boot={number} id=9ad7e5a436520384 chapter=1 "
                r"byte=628 size=25 turns=2 crc32=([a-f0-9]{8})")
    match = re.fullmatch(expected, traces[0]) if len(traces) == 1 else None
    results = [line for line in lines if line.startswith("SINOPIA ")]
    if not match or results != [
        "SINOPIA esp32s3 psram_bytes=8388608", f"SINOPIA PASS crc32={match[1]}"
    ] or any(line.startswith("SD ") for line in lines):
        raise SystemExit(f"Boot {number} did not complete as expected\n" + "\n".join(lines[-50:]))
    return match[1]


def main():
    if not BUILD.is_dir():
        raise SystemExit("Build the x4-persistent release first")
    with tempfile.TemporaryDirectory(prefix="x4-persistent-", dir=BUILD) as scratch:
        work = Path(scratch)
        make_image(work)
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
