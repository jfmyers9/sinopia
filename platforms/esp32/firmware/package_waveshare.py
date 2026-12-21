"""Package the current Waveshare ELF and check its partition without a device."""
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parent
BUILD = ROOT / "target/xtensa-esp32s3-espidf/release"
IDF = Path(os.environ.get("IDF_PATH", ROOT / ".embuild/espressif/esp-idf/v5.5.5"))
PARTITIONS = IDF / "components/partition_table"


def main():
    table = BUILD / "waveshare-partitions.bin"
    image = BUILD / "waveshare-app.bin"
    subprocess.run([
        sys.executable, PARTITIONS / "gen_esp32part.py", "--flash-size", "16MB",
        ROOT / "waveshare.csv", table,
    ], check=True)
    subprocess.run([
        sys.executable, "-m", "esptool", "--chip", "esp32s3", "elf2image",
        "--flash_size", "16MB", "--flash_mode", "dio", "--flash_freq", "80m",
        "-o", image, BUILD / "sinopia-s3",
    ], check=True)
    subprocess.run([
        sys.executable, PARTITIONS / "check_sizes.py", "--offset", "0x8000",
        "partition", "--type", "app", "--subtype", "factory", table, image,
    ], check=True)


if __name__ == "__main__":
    main()
