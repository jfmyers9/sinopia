"""Check the winit simulator with actual X11 pointer, key and resize events."""
import os
from pathlib import Path
import subprocess
import sys

from native_resume import launch


def run(binary, output):
    output.mkdir(parents=True)
    env = {**os.environ, "WINIT_X11_SCALE_FACTOR": "1"}
    for name in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
        env.pop(name, None)

    frames = output / "reference"
    subprocess.run([binary, "--device", "x4-pro", "--root", output / "script",
                    "--script", "down", "--frames", frames], check=True, timeout=15)
    initial, turned = [file.read_bytes().split(b"\n", 3)[3] for file in sorted(frames.glob("*.pgm"))]
    assert initial != turned

    def click(window, x, y):
        subprocess.run(["xdotool", "mousemove", "--window", window.id, str(x), str(y),
                        "click", "1"], check=True, timeout=5)

    def quit_window(window):
        window.key("q")
        assert window.process.wait(timeout=10) == 0

    def check_pixels(window, name, reference):
        # Keep a pixel-for-pixel portrait panel above the 56 px toolbar.
        def capture():
            pixels = subprocess.check_output(
                ["import", "-window", window.id, "-depth", "8", "gray:-"], timeout=5)
            if len(pixels) != 480 * 856:
                return b""
            (output / f"{name}.pgm").write_bytes(b"P5\n480 856\n255\n" + pixels)
            return pixels[:480 * 800]

        window.wait(name, capture, lambda pixels: pixels == reference)

    for restart in (False, True):
        card = output / "portrait"
        with launch([binary, "--root", card, "--delay-ms", "30"], env,
                    output / f"portrait-{int(restart)}.log") as window:
            subprocess.run(["xdotool", "windowsize", window.id, "480", "856"], check=True, timeout=5)
            check_pixels(window, "reopened" if restart else "open", turned if restart else initial)
            if not restart:
                click(window, 240, 830)  # Next, the centre of the SD toolbar.
                check_pixels(window, "turned", turned)
                window.key("Up")
                check_pixels(window, "previous", initial)
                window.key("Down")
                check_pixels(window, "next", turned)
            quit_window(window)
        assert (card / "Sinopia/9ad7e5a436520384.position").read_text() == "2:1:0"

    # The Paperwhite shelf needs Select first. Prove a displayed turn was saved.
    card = output / "paperwhite"
    with launch([binary, "--device", "pw5", "--root", card], env, output / "pw5.log") as window:
        state = card / "Sinopia"
        window.key("Return")
        window.wait("open sample", lambda: (state / "recent.ids").exists(), bool)
        window.key("Right")
        save = state / "9ad7e5a436520384.position"
        window.wait("turn saved", lambda: save.read_text() if save.exists() else "",
                    lambda value: value == "2:1:0")
        quit_window(window)


if __name__ == "__main__":
    run(Path(sys.argv[1]), Path(sys.argv[2]))
