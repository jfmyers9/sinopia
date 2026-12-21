"""Boot the current release build in Espressif QEMU and save a single UART run."""
import argparse
from pathlib import Path
import subprocess
import time

FIRMWARE = Path(__file__).resolve().parent
BUILD = FIRMWARE / "target/xtensa-esp32s3-espidf/release"


def make_image():
    # esp-idf-sys installs esptool alongside its private ESP-IDF checkout.
    envs = list(FIRMWARE.glob(".embuild/espressif/python_env/idf5.5_*/bin/python"))
    if len(envs) != 1 or not (BUILD / "sinopia-s3").exists():
        raise SystemExit("Build the firmware in release mode with the local IDF 5.5 tools first")
    tool = [envs[0], "-m", "esptool", "--chip", "esp32s3"]
    flash = ["--flash_size", "16MB", "--flash_mode", "dio", "--flash_freq", "80m"]
    subprocess.run(tool + ["elf2image", *flash, "-o", "app.bin", "sinopia-s3"],
                   cwd=BUILD, check=True)
    # Match IDF's flash_args for sdkconfig.defaults. Only write a virtual disk.
    subprocess.run(tool + [
        "merge_bin", *flash, "--fill-flash-size", "16MB", "-o", "qemu.bin",
        "0x0", "bootloader.bin", "0x8000", "partition-table.bin", "0x10000", "app.bin",
    ], cwd=BUILD, check=True)


def boot(build=BUILD):
    log = build / "qemu-uart.log"
    log.write_bytes(b"")
    command = [
        "qemu-system-xtensa", "-M", "esp32s3", "-m", "8M",
        "-global", "driver=ssi_psram,property=is_octal,value=true",
        "-drive", "file=qemu.bin,if=mtd,format=raw",
        "-nographic", "-monitor", "none", "-serial", f"file:{log.name}",
    ]
    with subprocess.Popen(command, cwd=build) as process:
        try:
            deadline = time.monotonic() + 45
            while process.poll() is None and time.monotonic() < deadline:
                time.sleep(0.1)
                # Ignore an incomplete final line while the UART is writing.
                lines = log.read_text(errors="replace").split("\n")[:-1]
                if any(line.startswith(("SINOPIA PASS ", "SINOPIA FAIL ")) for line in lines):
                    for line in lines:
                        if line.startswith(("SINOPIA ", "MEM ", "FRAME ")):
                            print(line)
                    print(f"UART log saved to {log}")
                    if any(line.startswith("SINOPIA FAIL ") for line in lines):
                        raise SystemExit(1)
                    return
            raise SystemExit(f"QEMU exited or timed out before completion. See {log}")
        finally:
            process.terminate()
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--image-only", action="store_true", help="package without booting")
    mode.add_argument("--boot-dir", type=Path, help="boot an already packaged qemu.bin here")
    args = parser.parse_args()
    if args.boot_dir is None:
        make_image()
    if not args.image_only:
        boot(args.boot_dir or BUILD)
