"""Build the four ESP-IDF variants from declared inputs in a disposable tree."""

import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def build(root, out, sdk):
    firmware = root / "platforms/esp32/firmware"
    release = firmware / "target/xtensa-esp32s3-espidf/release"
    # Reuse only the IDF installation. Generated sdkconfig, Cargo products and
    # CMake state stay private to this action, separate from the source checkout.
    env = dict(os.environ, ESP_IDF_TOOLS_INSTALL_DIR=f"custom:{sdk}")
    # The standalone packaging helpers look up the same SDK via .embuild.
    (firmware / ".embuild").mkdir()
    (firmware / ".embuild/espressif").symlink_to(sdk, target_is_directory=True)
    for variant, features in [
        ("headless", ""),
        ("dump-frame", "dump-frame"),
        ("waveshare", "waveshare"),
        ("waveshare-dump", "waveshare,dump-frame"),
    ]:
        command = ["cargo", "+esp", "build", "--release", "--locked"]
        if features:
            command.extend(["--features", features])
        subprocess.run(command, cwd=firmware, env=env, check=True)
        (python,) = sdk.glob("python_env/idf5.5_*/bin/python")
        dest = out / variant
        dest.mkdir(exist_ok=True)
        for name in ("sinopia-s3", "bootloader.bin"):
            shutil.copyfile(release / name, dest / name)
        if variant.startswith("waveshare"):
            subprocess.run([python, "package_waveshare.py"], cwd=firmware, check=True)
            shutil.copyfile(release / "waveshare-partitions.bin", dest / "partition-table.bin")
            shutil.copyfile(release / "waveshare-app.bin", dest / "app.bin")
        else:
            subprocess.run([python, "qemu.py", "--image-only"], cwd=firmware, check=True)
            for name in ("partition-table.bin", "app.bin"):
                shutil.copyfile(release / name, dest / name)
            if variant == "dump-frame":
                shutil.copyfile(release / "qemu.bin", dest / "qemu.bin")


def main():
    if not shutil.which("ldproxy") or not os.environ.get("LIBCLANG_PATH"):
        raise SystemExit("Load the espup environment and use --config=esp. See docs/bazel.md")
    sdk = Path(os.environ.get("SINOPIA_ESP_TOOLS", Path.home() / ".cache/sinopia/esp-idf"))
    if not sdk.is_absolute():
        raise SystemExit("SINOPIA_ESP_TOOLS must be an absolute path")
    sdk.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(prefix="sinopia-s3-") as temp:
        root = Path(temp).resolve()
        for source in sys.argv[2:]:
            dest = root / source
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, dest)
        build(root, Path(sys.argv[1]).resolve(), sdk)


if __name__ == "__main__":
    main()
