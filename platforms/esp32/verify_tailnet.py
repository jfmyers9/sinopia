"""Run the offline Waveshare SD test with a downloaded copy of The Tide Clock."""
import argparse
import os
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("epub", type=Path, help="completed Tide Clock download")
    path = parser.parse_args().epub.absolute()
    if path.is_symlink() or not path.is_file():
        parser.error("expected a regular EPUB file")

    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("SINOPIA_", "TAILSCALE_", "TS_"))}
    for key in ("SINOPIA_OPDS_PASSWORD", "SINOPIA_SYNC_PASSWORD", "TS_AUTHKEY"):
        env[key] = "sinopia-host-only-fixture"
    env["SINOPIA_STAGED_EPUB"] = str(path)
    harness = os.environ.get("SINOPIA_TEST_WAVESHARE")
    command = [harness] if harness else [
        "cargo", "test", "--locked", "--offline", "-p", "sinopia-esp32",
        "--features", "sdcard", "--test", "waveshare", "--",
    ]
    result = subprocess.run(
        [*command, "--exact", "resume::tailnet::staged_tide_clock", "--nocapture"],
        cwd=ROOT, env=env, stdout=subprocess.PIPE,
    )
    # Cargo also succeeds when a renamed test no longer matches the filter.
    if result.returncode or b"Verified external Waveshare EPUB" not in result.stdout:
        raise SystemExit("Waveshare staged EPUB verification failed")
    print("Waveshare SD verified the download, interrupted copy, button turns, "
          "offline resume and local state.")


if __name__ == "__main__":
    main()
