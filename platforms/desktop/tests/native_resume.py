"""Drive the native X11 reader through a directory-mode restart."""

import argparse
from contextlib import contextmanager
import os
from pathlib import Path
import shutil
import subprocess
import time


FIXTURE = Path(__file__).resolve().parent / "fixtures" / "the-tide-clock.epub"
LIBRARY = "↑ ↓ select"
EPUB_TITLE = "The Tide Clock"
OTHER_TITLE = "A different book.txt"


class Window:
    def __init__(self, process):
        self.process = process
        self.id = self.wait("visible window", self.find, bool).splitlines()[0]
        subprocess.run(["xdotool", "windowfocus", "--sync", self.id], check=True, timeout=5)

    def find(self):
        # xdotool returns 1 while the process has no visible window.
        return subprocess.run(
            ["xdotool", "search", "--onlyvisible", "--pid", str(self.process.pid)],
            capture_output=True, text=True, timeout=5,
        ).stdout.strip()

    def wait(self, description, read, matches):
        deadline = time.monotonic() + 10
        while True:
            status = self.process.poll()
            if status is not None:
                raise AssertionError(f"Sinopia exited with status {status} waiting for {description}")
            value = read()
            if matches(value):
                return value
            if time.monotonic() >= deadline:
                observed = f"{len(value)} bytes" if isinstance(value, bytes) else repr(value)
                raise AssertionError(f"Timed out waiting for {description}. Last observed {observed}")
            time.sleep(0.05)

    def title(self, description, matches):
        return self.wait(description, lambda: subprocess.check_output(
            ["xdotool", "getwindowname", self.id], text=True, timeout=5,
        ).strip(), matches)

    def selected(self, name):
        self.title(f"library with {name} selected", lambda title: (
            title.startswith(LIBRARY) and title.endswith(f"  •  {name}")
        ))

    def key(self, *keys):
        subprocess.run(["xdotool", "key", *keys], check=True, timeout=5)

    def frame(self, path, expected):
        # A title can update before softbuffer presents the corresponding frame.
        magic, geometry, depth, pixels = expected.split(b"\n", 3)
        header = b"\n".join((magic, geometry, depth, b""))

        def capture():
            actual = subprocess.check_output(
                ["import", "-window", self.id, "-depth", "8", "gray:-"], timeout=5,
            )
            path.write_bytes(header + actual)
            return actual

        self.wait(f"{path.stem} pixels to match the CLI export", capture, lambda actual: actual == pixels)

    def statistics(self, sessions):
        self.key("s")
        self.title(f"statistics with {sessions} sessions and one turn", lambda title: (
            title.startswith("Reading statistics  •  ")
            and f"  •  Sessions   {sessions}  •  Page turns   1  •  " in title
            and "Not saved to disk" not in title
        ))

    def quit_library(self):
        self.key("Escape")
        status = self.process.wait(timeout=10)
        assert status == 0, f"Sinopia quit with status {status}"


@contextmanager
def launch(command, env, log_path):
    with log_path.open("wb") as log, subprocess.Popen(
        command, env=env, stdout=log, stderr=subprocess.STDOUT,
    ) as process:
        try:
            yield Window(process)
        finally:
            if process.poll() is None:
                process.kill()


def exercise(binary, profile, run):
    books = run / "books"
    books.mkdir(parents=True)
    epub = books / "original.epub"
    shutil.copyfile(FIXTURE, epub)
    (books / OTHER_TITLE).write_text("An unrelated book in the same library.\n", encoding="utf-8")

    env = {**os.environ, "WINIT_X11_SCALE_FACTOR": "1", "SINOPIA_CACHE_DIR": ""}
    for name in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
        env.pop(name, None)
    for name in ("PROGRESS", "SETTINGS", "STATISTICS"):
        env[f"SINOPIA_{name}_DIR"] = str(run / name.lower())

    command = [binary, "--profile", profile, "--pixel-format", "mono1", "--frame-budget", "48000"]
    interactive = [*command, "--book-settings", books]

    def reference(label, size, page):
        # Aa changes size while retaining the 24 px defaults for margins and spacing.
        image = subprocess.check_output(
            [*command, "--font-size", str(size), "--margin", "30", "--line-gap", "6",
             "--page", str(page), "--output", "-", epub],
            env=env, timeout=10,
        )
        (run / f"expected-{label}.pgm").write_bytes(image)
        return image

    initial = reference("initial", 24, 1)
    resized = reference("resized", 25, 1)
    turned = reference("turned", 25, 2)
    assert initial != resized and resized != turned, "The fixture must distinguish these pages"

    with launch(interactive, env, run / "first-process.log") as first:
        first.selected(OTHER_TITLE)
        first.key("Down")
        first.selected(EPUB_TITLE)
        first.key("Return")
        opening_title = first.title("first EPUB page", lambda title: title.startswith("Page 1"))
        first.frame(run / "initial.pgm", initial)

        first.key("a")
        first.title("Aa menu", lambda title: title.startswith("Aa  •  "))
        first.key("Right", "Return")
        first.title("page after applying larger type", lambda title: title == opening_title)
        first.frame(run / "resized.pgm", resized)

        first.key("Right")
        turned_title = first.title("next EPUB page", lambda title: (
            title.startswith("Page ") and title != opening_title
        ))
        first.frame(run / "turned.pgm", turned)
        first.statistics(1)
        first.key("Escape")
        first.title("page after closing statistics", lambda title: title == turned_title)
        first.key("Escape")
        first.selected(EPUB_TITLE)
        first.quit_library()

    epub.rename(books / "renamed.epub")

    with launch(interactive, env, run / "second-process.log") as second:
        # The EPUB was originally second. It must now lead Continue Reading.
        second.selected(EPUB_TITLE)
        second.key("Return")
        second.title("resumed EPUB page", lambda title: title == turned_title)
        second.frame(run / "resumed.pgm", turned)
        # Reopening starts a second session. It must not register another turn.
        second.statistics(2)
        second.key("Escape")
        second.title("resumed page after closing statistics", lambda title: title == turned_title)
        second.key("Escape")
        second.selected(EPUB_TITLE)
        second.quit_library()

    print(f"{profile}: resumed the same pixels after quit, rename and relaunch; two sessions, one turn")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("artifacts", type=Path)
    args = parser.parse_args()
    for profile in ("x4-pro", "waveshare"):
        exercise(args.binary.resolve(), profile, args.artifacts.resolve() / profile)
