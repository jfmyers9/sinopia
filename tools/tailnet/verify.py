"""Exercise a real, temporary shelf end-to-end without contacting a tailnet."""

import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading

import server
import share


ROOT = Path(__file__).resolve().parents[2]
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
EPUB = ROOT / "examples/the-tide-clock.epub"


def download(origin: str, mode: str, directory: Path) -> Path:
    env = {k: v for k, v in os.environ.items() if not k.startswith("SINOPIA_")}
    # Keep the restricted commands HTTPS-only. The fixture deliberately uses
    # the same OPDS clients over their ordinary literal-loopback test path.
    result = subprocess.run(
        [TARGET / "debug/sinopia", mode, origin + "/opds.xml", directory],
        input="1\nClock.epub\nq\n", text=True, capture_output=True,
        env=env, timeout=30, check=True,
    )
    book = directory / "Clock.epub"
    if list(directory.iterdir()) != [book] or book.read_bytes() != EPUB.read_bytes():
        raise AssertionError(f"{mode} did not stage the selected book: {result.stderr}")
    if ("Device import" in result.stdout) != (mode == "--opds-device"):
        raise AssertionError("wrong reader target")
    return book


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--browser", action="store_true", help="also run installed Chromium")
    parser.add_argument("--devices", action="store_true", help="also run SD and Kindle simulators")
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        local = Path(folder).resolve()
        desktop, staging = local / "desktop", local / "staging"
        desktop.mkdir()
        staging.mkdir()
        with share.snapshot(TARGET / "web", [EPUB]) as files:
            with server.make_server(files, "books.example.ts.net", 0) as httpd:
                origin = f"http://127.0.0.1:{httpd.server_port}"
                worker = threading.Thread(target=httpd.serve_forever)
                worker.start()
                try:
                    saved = download(origin, "--opds", desktop)
                    staged = download(origin, "--opds-device", staging)
                    if options.browser:
                        subprocess.run(["node", "tools/tailnet/verify_web.mjs", origin],
                                       cwd=ROOT, timeout=90, check=True)
                finally:
                    httpd.shutdown()
                    worker.join()

        # The server has stopped and the private snapshot has been removed.
        frame = subprocess.check_output([TARGET / "debug/sinopia", saved, "--output", "-"],
                                        cwd=ROOT, timeout=20)
        pixels = frame.removeprefix(b"P5\n480 800\n255\n")
        if len(pixels) != 480 * 800 or min(pixels) == 255:
            raise AssertionError("empty offline desktop page")
        print("Both OPDS imports matched the selected EPUB. Desktop rendered it offline.")
        if options.devices:
            for host in ("esp32", "kindle"):
                subprocess.run([sys.executable, "-B", f"platforms/{host}/verify_tailnet.py", staged],
                               cwd=ROOT, timeout=300, check=True)


if __name__ == "__main__":
    main()
