"""Build and validate the full X4 Pro application image offline. Never flash."""
from pathlib import Path
import subprocess
import sys
import tempfile

from tailnet import build


def main():
    build.main()
    release = build.FIRMWARE / "target/tailnet/xtensa-esp32s3-espidf/release"
    output = release / "sinopia-x4-pro.bin"
    # A failed image check must not replace the last validated build.
    with tempfile.TemporaryDirectory(dir=release) as tmp:
        candidate = Path(tmp) / output.name
        subprocess.run([
            sys.executable, "-m", "esptool", "--chip", "esp32s3", "elf2image",
            "--flash_mode", "dio", "--flash_freq", "80m", "--flash_size", "16MB",
            "-o", candidate, release / "sinopia-s3",
        ], check=True)
        subprocess.run([sys.executable, "-B", build.FIRMWARE / "check_x4_fonts.py",
                        candidate], check=True)
        candidate.replace(output)
    print(f"X4 Pro app image: {output}")


if __name__ == "__main__":
    main()
