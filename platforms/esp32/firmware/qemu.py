"""Boot the current release build in Espressif QEMU and save a single UART run."""
import argparse
from pathlib import Path
import subprocess
import sys
import time

FIRMWARE = Path(__file__).resolve().parent
BUILD = FIRMWARE / "target/xtensa-esp32s3-espidf/release"
LOG = BUILD / "qemu-uart.log"


def make_image(x4_pro):
    # esp-idf-sys installs esptool alongside its private ESP-IDF checkout.
    envs = list(FIRMWARE.glob(".embuild/espressif/python_env/idf5.5_*/bin/python"))
    if len(envs) != 1 or not (BUILD / "sinopia-s3").exists():
        raise SystemExit("Build the firmware in release mode with the local IDF 5.5 tools first")
    tool = [envs[0], "-m", "esptool", "--chip", "esp32s3"]
    flash = ["--flash_size", "16MB", "--flash_mode", "dio", "--flash_freq", "80m"]
    subprocess.run(tool + ["elf2image", *flash, "-o", "app.bin", "sinopia-s3"],
                   cwd=BUILD, check=True)
    partitions = FIRMWARE / ".embuild/espressif/esp-idf/v5.5.5/components/partition_table"
    table = "partition-table.bin"
    if x4_pro:
        # The full reader exceeds IDF's 1500 KiB factory slot. Reuse the
        # development 3 MiB layout on virtual flash only, at the same offsets.
        table = "qemu-partitions.bin"
        subprocess.run([envs[0], partitions / "gen_esp32part.py", "--flash-size", "16MB",
                        FIRMWARE / "waveshare.csv", table], cwd=BUILD, check=True)
    subprocess.run([envs[0], partitions / "check_sizes.py", "--offset", "0x8000",
                    "partition", "--type", "app", "--subtype", "factory", table, "app.bin"],
                   cwd=BUILD, check=True)
    subprocess.run(tool + [
        "merge_bin", *flash, "--fill-flash-size", "16MB", "-o", "qemu.bin",
        "0x0", "bootloader.bin", "0x8000", table, "0x10000", "app.bin",
    ], cwd=BUILD, check=True)


def boot():
    LOG.write_bytes(b"")
    command = [
        "qemu-system-xtensa", "-M", "esp32s3", "-m", "8M",
        "-global", "driver=ssi_psram,property=is_octal,value=true",
        "-drive", "file=qemu.bin,if=mtd,format=raw",
        "-nographic", "-monitor", "none", "-serial", f"file:{LOG.name}",
    ]
    with subprocess.Popen(command, cwd=BUILD) as process:
        try:
            deadline = time.monotonic() + 45
            while process.poll() is None and time.monotonic() < deadline:
                time.sleep(0.1)
                # Ignore an incomplete final line while the UART is writing.
                lines = LOG.read_text(errors="replace").split("\n")[:-1]
                if any(line.startswith(("SINOPIA PASS ", "SINOPIA FAIL ")) for line in lines):
                    for line in lines:
                        if line.startswith(("SINOPIA ", "MEM ", "FRAME ", "X4 ", "PANEL ")):
                            print(line)
                    print(f"UART log saved to {LOG}")
                    if any(line.startswith("SINOPIA FAIL ") for line in lines):
                        raise SystemExit(1)
                    return
            raise SystemExit(f"QEMU exited or timed out before completion. See {LOG}")
        finally:
            process.terminate()
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--x4-pro", action="store_true", help="use the larger virtual slot and compare with the host")
    args = parser.parse_args()
    make_image(args.x4_pro)
    boot()
    if args.x4_pro:
        subprocess.run([sys.executable, FIRMWARE / "verify_x4.py", LOG], check=True)
