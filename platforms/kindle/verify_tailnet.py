"""Exercise a completed Tide Clock download on two offline Paperwhite hosts."""
import argparse
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from verify import EPUB, PANELS, build_library, desktop_page, records


def download(path):
    if (not path.is_absolute() or path.suffix.lower() != ".epub"
            or path.is_symlink() or not path.is_file()):
        raise ValueError("expected an absolute path to a regular downloaded EPUB")
    # Only this small, unchanged sample has the expected two-page trace.
    expected = EPUB.read_bytes()
    with path.open("rb") as source:
        data = source.read(len(expected) + 1)
    if data != expected:
        raise ValueError("download differs from the original The Tide Clock EPUB")
    return data


def verify_host(executable, data, root, profile, width, height, size):
    books, state = root / "books", root / "state"
    books.mkdir()
    screen = state / "screen.pgm"
    book = books / "Reader copy.epub"
    partial = books / "Reader copy.epub.part"

    def run(*keys):
        # No inherited credentials, catalog URL or path back to the download.
        output = subprocess.check_output(
            [executable, profile, books, state], cwd=root, env={},
            input="\n".join(keys) + "\n", timeout=10, text=True,
        )
        events = [line for line in output.splitlines() if " ReadingPosition " in line]
        return events, screen.read_bytes()

    empty = run("back")
    with tempfile.TemporaryDirectory(prefix="sinopia-publisher-") as host:
        # Disposable siblings stand in for private files. Never enumerate the
        # real download directory or copy a directory tree into the reader.
        staged = Path(host) / "0001.epub"
        staged.write_bytes(data)
        staged.with_name("credentials").write_bytes(b"host-only-credentials")
        staged.with_suffix(".position").write_bytes(b"host-only-progress")
        (Path(host) / "statistics").mkdir()
        (Path(host) / "statistics" / "history").write_bytes(b"host-only-history")

        partial.write_bytes(data[:len(data) // 2])
        if run("select", "back") != empty or records(state):
            raise AssertionError("interrupted transfer appeared on the shelf or created a save")
        # Retry with the simulator stopped. Publish only after a byte check.
        shutil.copyfile(staged, partial)
        if partial.read_bytes() != data:
            raise AssertionError("incomplete device copy")
        partial.rename(book)

    if set(root.rglob("*")) != {books, book, state, screen} or book.read_bytes() != data:
        raise AssertionError("expected only the EPUB and an empty reader state")
    expected = desktop_page(profile, "gray8", width * height, size, 2, book)
    events, turned = run("select", "right")
    positions = list(state.glob("*.position"))
    if len(positions) != 1:
        raise AssertionError(f"{profile}: expected one save, found {len(positions)}")
    position = positions[0]
    key = position.stem
    if not re.fullmatch("[0-9a-f]{16}", key) or position.read_bytes() != b"2:1:0":
        raise AssertionError("expected a local chapter two save after the turn")
    start = "ReadingPosition { chapter: Some(0), byte_offset: 0 }"
    passage = "ReadingPosition { chapter: Some(1), byte_offset: 0 }"
    close = [f"{key} Close {passage}", f"Last passage {passage}"]
    if events != [f"{key} Open {start}", f"{key} Turn {passage}", *close] or turned != expected:
        raise AssertionError(f"{profile}: downloaded book did not reach the desktop passage")

    # The shelf and the restarted reader must work with the publisher gone.
    saved = records(state)
    if Path(f"statistics/{key}.txt") not in saved:
        raise AssertionError("the local turn produced no history")
    shelf = run("back")
    partial.write_bytes(data[:len(data) // 2])
    if shelf[0] or run("back") != shelf or records(state) != saved:
        raise AssertionError("interrupted retry changed the shelf or reader state")
    events, resumed = run("select")
    if events != [f"{key} Open {passage}", *close] or resumed != turned:
        raise AssertionError(f"{profile}: fresh process did not resume the same passage")
    if position.read_bytes() != saved[Path(position.name)] or book.read_bytes() != data:
        raise AssertionError("resume changed the saved position or EPUB")
    print(f"{profile}: interrupted copy ignored, EPUB-only transfer, offline resume at 1:0 passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("epub", type=Path, help="absolute path to the downloaded Tide Clock EPUB")
    args = parser.parse_args()
    try:
        sample = download(args.epub)
    except (ValueError, OSError) as error:
        parser.error(str(error))
    simulator = build_library()
    for panel in PANELS:
        with tempfile.TemporaryDirectory(prefix="sinopia-kindle-offline-") as directory:
            verify_host(simulator, sample, Path(directory), *panel)
