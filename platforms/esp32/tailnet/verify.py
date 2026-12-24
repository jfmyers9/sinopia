"""Build the isolated ESP32-S3 link probe and exercise synthetic routes in QEMU."""
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent


def main():
    env = dict(os.environ, IDF_TARGET="esp32s3", IDF_COMPONENT_MANAGER="0")
    source = Path(env["ML_SOURCE"]).resolve()
    env["ML_SOURCE"] = str(source)
    git = ["git", "-C", source]
    revision = subprocess.check_output(git + ["rev-parse", "HEAD"], text=True).strip()
    if revision != (HERE / "revision").read_text().strip() or subprocess.check_output(
        git + ["status", "--porcelain", "--ignored", "--", "components/microlink"]
    ):
        raise SystemExit("Expected a clean, pinned MicroLink checkout")
    idf = Path(env["IDF_PATH"]) / "tools/idf.py"
    with tempfile.TemporaryDirectory(prefix="sinopia-link-") as tmp:
        build = Path(tmp)
        subprocess.run([sys.executable, idf, "-C", HERE, "-B", build, "-D",
                        f"SDKCONFIG={build}/sdkconfig", "build"], env=env, check=True)
        verify(build)


def memory(data):
    samples = re.findall(rb"PROBE (\w+) internal=(\d+) largest=(\d+) psram=(\d+)", data)
    if [s[0] for s in samples] != [b"before", b"allocated", b"waiting", b"released"] * 10:
        raise SystemExit("Missing or unexpected lifecycle sample")
    for index, pool in enumerate(("internal", "largest block", "PSRAM"), start=1):
        values = [int(s[index]) for s in samples]
        warm = values[3]
        if min(values[7::4]) + 1024 < warm:
            raise SystemExit(f"{pool} fell over 1 KiB below the first released sample")
        print(f"{pool} bytes: before={values[0]} minimum={min(values)} "
              f"first released={warm} last released={values[-1]}")


def verify(build):
    symbols = subprocess.check_output(
        ["xtensa-esp32s3-elf-nm", "--defined-only", "sinopia_tailnet_link.elf"],
        cwd=build, text=True,
    )
    defined = {line.split()[-1] for line in symbols.splitlines() if line.strip()}
    for symbol in ("microlink_init", "microlink_start", "microlink_stop",
                   "microlink_destroy", "ml_wg_mgr_post_request", "sinopia_peer_step",
                   "ml_wg_mgr_peer_is_up", "esp_tls_conn_new_async"):
        if symbol not in defined:
            raise SystemExit(f"Missing native symbol {symbol}")
    app = "sinopia_tailnet_link.bin"
    subprocess.run([sys.executable, "-m", "esptool", "--chip", "esp32s3", "merge_bin",
                    "--fill-flash-size", "16MB", "--flash_mode", "dio", "--flash_freq",
                    "80m", "--flash_size", "16MB", "-o", "probe.bin",
                    "0x0", "bootloader/bootloader.bin", "0x8000",
                    "partition_table/partition-table.bin", "0x10000", app],
                   cwd=build, check=True)
    log = build / "uart.log"
    log.write_bytes(b"")
    with subprocess.Popen([
        "qemu-system-xtensa", "-M", "esp32s3", "-m", "8M", "-nic", "none",
        "-global", "driver=ssi_psram,property=is_octal,value=true",
        "-drive", "file=probe.bin,if=mtd,format=raw", "-nographic", "-monitor", "none",
        "-serial", "file:uart.log",
    ], cwd=build) as qemu:
        try:
            end = time.monotonic() + 45
            while qemu.poll() is None and time.monotonic() < end:
                data = log.read_bytes()
                if b"SINOPIA ROUTE FAIL" in data or b"Guru Meditation" in data:
                    break
                if b"SINOPIA ROUTE PASS" in data:
                    memory(data)
                    print(f"QEMU route guards passed, standalone image {(build / app).stat().st_size} bytes")
                    return
                time.sleep(0.1)
            raise SystemExit("Route check failed\n" + log.read_text(errors="replace")[-900:])
        finally:
            qemu.terminate()


if __name__ == "__main__":
    main()
