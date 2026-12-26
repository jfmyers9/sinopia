"""Compare Paperwhite frames with desktop and verify offline filesystem restarts."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import zipfile

ROOT = Path(__file__).resolve().parents[2]
EPUB = ROOT / "examples/the-tide-clock.epub"
PANELS = [("pw5", 1236, 1648, 42), ("pw6", 1264, 1680, 44)]
UNPACK = [bytes(255 if byte & (128 >> bit) else 0 for bit in range(8))
          for byte in range(256)]


def cargo(*args):
    return subprocess.check_output(
        ["cargo", "run", "--locked", "--offline", "--quiet", *args],
        cwd=ROOT, env={**os.environ, "SINOPIA_CACHE_DIR": ""},
    )


def expand(frame, width, stride):
    # Mono1 is MSB first. Discard white padding only at the end of each row.
    pixels = bytearray()
    for offset in range(0, len(frame), stride):
        row = b"".join(UNPACK[b] for b in frame[offset:offset + stride])
        if any(p != 255 for p in row[width:]):
            raise SystemExit("Nonwhite Mono1 padding")
        pixels.extend(row[:width])
    return pixels


def desktop_page(profile, fmt, payload, size, page, book=EPUB, *, options=()):
    return cargo("-p", "sinopia", "--no-default-features", "--",
                 "--profile", profile, "--embedded-limits", "--pixel-format", fmt,
                 "--frame-budget", str(payload), "--font-size", str(size),
                 "--page", str(page), "--output", "-", *options, str(book))


def verify(profile, width, height, size, fmt):
    stride = width if fmt == "gray8" else (width + 7) // 8
    payload = stride * height
    trace = cargo("--manifest-path", "platforms/kindle/Cargo.toml",
                  "--example", "paperwhite", "--", profile, fmt)
    if len(trace) != 6 * payload:
        raise SystemExit(f"{profile} {fmt} expected six {payload}-byte frames")
    frames = [memoryview(trace)[i:i + payload] for i in range(0, len(trace), payload)]
    first, turn, menu, draft, applied, resumed = frames
    if turn == menu or menu == draft or turn == applied or applied != resumed:
        raise SystemExit(f"{profile} {fmt} unexpected Aa or resume frames")

    # The fixture's first chapter occupies one page at each tested size.
    for name, frame, page, px in [("open", first, 1, size), ("turn", turn, 2, size),
                                  ("apply", applied, 2, size + 1)]:
        pgm = desktop_page(profile, fmt, payload, px, page)
        header = f"P5\n{width} {height}\n255\n".encode()
        pixels = pgm[len(header):]
        if not pgm.startswith(header) or len(pixels) != width * height or min(pixels) == 255:
            raise SystemExit(f"Invalid desktop export for {profile} {fmt} {name}")
        actual = frame if fmt == "gray8" else expand(frame, width, stride)
        if actual != pixels:
            offset = next(i for i, p in enumerate(pixels) if actual[i] != p)
            raise SystemExit(f"{profile} {fmt} {name} differs at ({offset % width}, {offset // width})")
    print(f"{profile} {fmt} matches desktop at open, turn, apply and resume ({payload} bytes/frame)")


def build_library():
    messages = subprocess.check_output([
        "cargo", "build", "--locked", "--offline", "--quiet", "-p", "sinopia-kindle",
        "--features", "filesystem", "--example", "kindle_library", "--message-format=json",
    ], cwd=ROOT, text=True)
    for message in map(json.loads, messages.splitlines()):
        if (message["reason"] == "compiler-artifact" and message["executable"]
                and message["target"]["name"] == "kindle_library"):
            return message["executable"]
    raise SystemExit("Cargo did not build kindle_library")


def long_book(path, paragraph_count=40):
    # Extend the first chapter so one turn leaves an interior byte anchor on both profiles.
    paragraphs = b"<p style='text-align:right'>Tide <sup>2</sup> and H<sub>2</sub>O.</p>"
    paragraphs += "".join(
        f"<p>The lighthouse keeper recorded bell {n}. The log marked the tide, "
        "the wind, and the lanterns still burning along the harbour wall.</p>"
        for n in range(1, paragraph_count + 1)
    ).encode()
    with zipfile.ZipFile(EPUB) as source, zipfile.ZipFile(path, "w") as target:
        for entry in source.infolist():
            data = source.read(entry).replace(b"The Tide Clock", b"The Lighthouse Log")
            if entry.filename == "OPS/text/part 1.xhtml":
                data = data.replace(b"</body>", paragraphs + b"</body>")
            target.writestr(entry, data)


def select_book(path):
    # The simulator starts at the first row of the native directory order.
    return "down\n" * list(path.parent.iterdir()).index(path) + "select\n"


def wait_for(process, label, ready):
    deadline = time.monotonic() + 10
    while process.poll() is None and time.monotonic() < deadline:
        if ready():
            return
        time.sleep(0.05)
    raise AssertionError(f"Timed out waiting for {label} (exit status {process.poll()})")


def show_page(process, screen, keys, expected, label):
    process.stdin.write(keys)
    process.stdin.flush()
    wait_for(process, label, lambda: screen.exists() and screen.read_bytes() == expected)


@contextmanager
def reader_process(command):
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, text=True) as process:
        try:
            yield process
        except (AssertionError, BrokenPipeError, subprocess.TimeoutExpired) as error:
            if process.poll() is None:
                process.kill()
                process.wait()
            raise AssertionError(f"{command[1]}: {error}\n{process.stdout.read()}") from error


def exit_reader(process):
    # Leave stdin open so only Back can end the run.
    process.stdin.write("back\nback\n")
    process.stdin.flush()
    if process.wait(timeout=10) != 0:
        raise AssertionError("Back did not return to the shelf and quit")
    return process.stdout.read()


def last_passage(output):
    match = re.search(r"^Last passage ReadingPosition \{ chapter: Some\(0\), "
                      r"byte_offset: ([1-9][0-9]*) \}$", output, re.MULTILINE)
    if not match:
        raise AssertionError(f"Expected a passage inside chapter one:\n{output}")
    return int(match[1])


def verify_actions(command, state):
    # Mark the second row. Only the first book has been read and has progress.
    recent = (state / "recent.ids").read_bytes()
    positions = {p.name: p.read_bytes() for p in state.glob("*.position")}

    def shelf(keys):
        output = subprocess.check_output(
            command, input="\n".join(keys.split()), text=True, timeout=10,
        )
        if "ReadingPosition" in output:
            raise AssertionError(f"Shelf actions emitted reading events: {output}")
        if (state / "recent.ids").read_bytes() != recent:
            raise AssertionError("Shelf actions changed recent books")
        if {p.name: p.read_bytes() for p in state.glob("*.position")} != positions:
            raise AssertionError("Shelf actions changed progress")
        return (state / "screen.pgm").read_bytes()

    plain = shelf("down")
    favourite = shelf("down menu select")
    both = shelf("down menu down select")
    if shelf("down") != both:
        raise AssertionError("Both shelf marks must survive a fresh launch")
    finished = shelf("down menu select")
    if len({plain, favourite, both, finished}) != 4:
        raise AssertionError("Expected four distinct shelf statuses")
    if shelf("down menu down select") != plain:
        raise AssertionError("Undoing both marks did not restore the original shelf")


def records(state):
    # Temporary fixtures contain only simulator records and the display.
    return {p.relative_to(state): p.read_bytes() for p in state.rglob("*")
            if p.is_file() and p.name != "screen.pgm"}


def read_only_shelf(command, state, keys):
    saved = records(state)
    output = subprocess.check_output(command, input="\n".join(keys.split()), text=True, timeout=10)
    if "ReadingPosition" in output or records(state) != saved:
        raise AssertionError(f"{keys}: shelf emitted a reader event or changed saved state")
    return (state / "screen.pgm").read_bytes()


def verify_overview(command, state):
    # Give the other book a real turn. The first book already survived a rename.
    subprocess.check_output(command, input="down\nselect\nright\nback\nback\n", text=True, timeout=10)
    if len(list(state.glob("*.position"))) != 2:
        raise AssertionError("Expected progress for two distinct books")

    def shelf(keys):
        return read_only_shelf(command, state, keys)

    # Use the same non-default focus on each fresh launch.
    plain = shelf("down")
    actions = "down menu " + "down " * 6 + "select"
    totals = shelf(actions)
    if totals == plain or shelf(actions) != totals:
        raise AssertionError("All books did not reproduce its saved summary after restart")
    if shelf(actions + " back") != plain:
        raise AssertionError("Dismissing All books did not restore the same shelf row")


def verify_transfer(command, book, position, old_anchor, old_page):
    # Stand in for the output of a host review with a real save made in
    # isolation from the same EPUB, one page further along at the same size.
    state = position.parent
    donor = state.parent / "donor"
    output = subprocess.check_output(
        [*command[:-1], donor], input=select_book(book) + "menu\nright\nselect\nright\nright\n",
        text=True, timeout=10,
    )
    anchor = last_passage(output)
    page = (donor / "screen.pgm").read_bytes()
    incoming = donor / position.name
    if anchor <= old_anchor or page == old_page or incoming.read_bytes() == position.read_bytes():
        raise AssertionError("Expected a different saved passage in the same chapter")

    # The other book is most recent. Inspect the renamed one on the second row.
    info = "down menu " + "down " * 7 + "select"
    before = read_only_shelf(command, state, info)
    shelf = read_only_shelf(command, state, "down")

    # All processes have exited. Replace only the matching publication's record.
    expected = records(state)
    expected[Path(position.name)] = incoming.read_bytes()
    incoming.replace(position)
    if records(state) != expected:
        raise AssertionError("Transfer affected history or unrelated records")

    after = read_only_shelf(command, state, info)
    if before == after or read_only_shelf(command, state, info + " back") != shelf:
        raise AssertionError("Sync info did not reflect the new byte or preserve shelf focus")

    # Dismiss Sync info and open the same row without restarting or moving focus.
    screen = state / "screen.pgm"
    history = records(state / "statistics")
    with reader_process(command) as reader:
        show_page(reader, screen, "\n".join(info.split()) + "\n", after, "Sync info")
        show_page(reader, screen, "back\nselect\n", page, "the transferred passage")
        # After Back, ordinary visible time may legitimately be credited.
        if not history or records(state / "statistics") != history:
            raise AssertionError("History changed on resume")
        output = exit_reader(reader)
    passage = f"ReadingPosition {{ chapter: Some(0), byte_offset: {anchor} }}"
    events = [line for line in output.splitlines() if " ReadingPosition " in line]
    wanted = [f"{position.stem} {cause} {passage}" for cause in ("Open", "Hidden", "Close")]
    if events != wanted + [f"Last passage {passage}"]:
        raise AssertionError(f"Unexpected events after transfer:\n{output}")
    if screen.read_bytes() != shelf or position.read_bytes() != expected[Path(position.name)]:
        raise AssertionError("Back did not preserve the transferred position and restore the shelf")


def verify_library(executable, profile, width, height, size):
    with tempfile.TemporaryDirectory(prefix="sinopia-kindle-resume-") as temp:
        root = Path(temp)
        books, state = root / "books", root / "state"
        books.mkdir()
        original, other = books / "original.epub", books / "other.epub"
        long_book(original)
        shutil.copyfile(EPUB, other)
        screen = state / "screen.pgm"
        command = [executable, profile, books, state]
        opened = desktop_page(profile, "gray8", width * height, size, 1, original)
        turned = desktop_page(profile, "gray8", width * height, size, 2, original)
        enlarged = desktop_page(profile, "gray8", width * height, size + 1, 2, original)
        if len({opened, turned, enlarged}) != 3:
            raise AssertionError(f"{profile}: desktop references must distinguish all three pages")

        with reader_process(command) as first:
            show_page(first, screen, select_book(original), opened, "the opened book")
            show_page(first, screen, "right\n", turned, "the next page")
            # Saving follows presentation. Wait for the atomic position write to finish.
            wait_for(first, "the saved position", lambda: any(state.glob("*.position")))
            position, = state.glob("*.position")
            saved = position.read_bytes()
            show_page(first, screen, "menu\nright\nselect\n", enlarged, "the reflowed page")
            anchor = last_passage(exit_reader(first))
        if screen.read_bytes() == enlarged or position.read_bytes() != saved:
            raise AssertionError("Expected the shelf and the original saved passage after Back")

        renamed = books / "renamed.EPUB"
        original.rename(renamed)
        other.rename(original)
        # A fresh shelf must focus the recently displayed book by identity,
        # even though a replacement now occupies its original path.
        reopened = subprocess.run(command, input="select\n", text=True,
                                  stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=10)
        if (reopened.returncode != 0 or last_passage(reopened.stdout) != anchor
                or screen.read_bytes() != enlarged or position.read_bytes() != saved):
            raise AssertionError(f"{profile}: renamed book did not restore its anchor and pixels\n"
                                 f"{reopened.stdout}")
        verify_actions(command, state)
        verify_overview(command, state)
        verify_transfer(command, renamed, position, anchor, enlarged)
    print(f"{profile} filesystem: resume, marks, All books, Sync info and offline transfer passed")


def verify_suspend(executable, profile, size):
    with tempfile.TemporaryDirectory(prefix="sinopia-kindle-sleep-") as temp:
        root = Path(temp)
        books, state = root / "Books", root / "Sinopia"
        books.mkdir()
        state.mkdir()
        long_book(books / "log.epub")
        (books / "notes.txt").write_bytes(b"margin notes")
        (state / "other.new").write_bytes(b"unrelated staging")
        originals = records(root)
        screen = state / "screen.pgm"

        def run(keys, expected):
            output = subprocess.check_output(
                [executable, profile, books, state], input="\n".join(keys.split()),
                text=True, timeout=10,
            )
            events = re.findall(r"^[0-9a-f]+ (\w+) ReadingPosition ", output, re.MULTILINE)
            if events != expected.split():
                raise AssertionError(f"{profile}: unexpected sleep events\n{output}")
            return last_passage(output)

        # Choose Sans and enlarge it. Ignore a turn while asleep, then turn
        # once more after waking. EOF during the second sleep is a cold stop.
        anchor = run("select right menu right down right select sleep right wake right sleep left",
                     "Open Turn Hidden Reflow Shown Suspend Resume Turn Suspend Close")
        page = screen.read_bytes()
        position, = state.glob("*.position")
        name = f"{position.stem}.txt"
        history = state / "statistics" / name
        if (position.read_text() != f"2:0:{anchor}"
                or (state / "sizes" / name).read_text() != str(size + 1)
                or (state / "typography" / name).read_text().split()[2] != "sans"
                or int(history.read_text().split()[3], 16) != 2):
            raise AssertionError(f"{profile}: unexpected checkpoint before cold restart")

        # Host progress has a pending rename. History is between FAT renames.
        position.with_suffix(".123.0.tmp").write_bytes(b"2:0:0")
        history.replace(history.with_suffix(".bak"))
        history.with_suffix(".new").write_bytes(b"1 torn")
        saved = records(state)
        resumed = run("select sleep", "Open Suspend Close")
        if resumed != anchor or screen.read_bytes() != page:
            raise AssertionError(f"{profile}: cold resume lost the acknowledged page")
        for path, data in saved.items():
            if path.parts[0] != "statistics" and (state / path).read_bytes() != data:
                raise AssertionError(f"{profile}: resume changed {path}")

        # Force a checkpoint even if the reopened page earned no visible time.
        if (run("select left sleep", "Open Turn Suspend Close") >= anchor
                or int(history.read_text().split()[3], 16) != 3):
            raise AssertionError(f"{profile}: cold restart lost or duplicated a turn")
        if any((root / p).read_bytes() != data for p, data in originals.items()):
            raise AssertionError(f"{profile}: changed a book or unrelated file")
    print(f"{profile} filesystem: sleep, interrupted history and cold resume at byte {anchor} passed")


def verify_typography(executable, profile, width, height, size):
    with tempfile.TemporaryDirectory(prefix="sinopia-kindle-font-") as temp:
        root = Path(temp)
        books, state = root / "books", root / "state"
        books.mkdir()
        shutil.copyfile(EPUB, books / "book.epub")
        # Page two starts at chapter two in both layouts. Apply Sans and
        # increase both spacing fields, then discard a switch back to Serif.
        actions = "select right menu down right down right down right select menu down left back"
        output = subprocess.check_output(
            [executable, profile, books, state], input="\n".join(actions.split()),
            text=True, timeout=10,
        )
        events = re.findall(r"^[0-9a-f]+ (\w+) ReadingPosition ", output, re.MULTILINE)
        if events != "Open Turn Hidden Reflow Shown Hidden Shown Close".split():
            raise AssertionError(f"{profile}: unexpected Aa events {events}")
        expected = desktop_page(profile, "gray8", width * height, size, 2, options=(
            "--font", "crates/sinopia-fonts/fonts/LiberationSans-Regular.ttf",
            "--margin", str(size + size // 4 + 1), "--line-gap", str(size // 4 + 1),
        ))
        if (state / "screen.pgm").read_bytes() != expected:
            raise AssertionError(f"{profile}: customized Sans page differs from desktop")
        # A new process must use the saved face, spacing and anchor together.
        subprocess.run([executable, profile, books, state], input="select\n",
                       text=True, stdout=subprocess.PIPE, timeout=10, check=True)
        if (state / "screen.pgm").read_bytes() != expected:
            raise AssertionError(f"{profile}: custom layout lost after restart")

        # Simulate an offline handoff to an interior word on that page.
        # Damage the *preceding* stored chapter without changing ZIP metadata.
        position, = state.glob("*.position")
        if position.read_bytes() != b"2:1:0":
            raise AssertionError("Expected the genuine turn into The Green Buoy")
        position.write_bytes(b"2:1:439")  # “need the other key”
        book = books / "book.epub"
        with zipfile.ZipFile(book) as src:
            first = src.read("OPS/text/part 1.xhtml")
        data = book.read_bytes()
        if data.count(first) != 1:
            raise AssertionError("Expected a single uncompressed first chapter")
        book.write_bytes(data.replace(first, b"\xff" + first[1:]))

        # Interrupt both settings rotations after moving the last committed
        # records aside. Uncommitted data must never supersede the backups.
        for folder, staged in [("sizes", b"19"), ("typography", b"incomplete")]:
            path = state / folder / f"{position.stem}.txt"
            path.replace(path.with_suffix(".bak"))
            path.with_suffix(".new").write_bytes(staged)

        def durable():
            return {p: data for p, data in records(state).items() if p.parts[0] != "statistics"}

        saved = durable()
        output = subprocess.check_output([executable, profile, books, state],
                                         input="select\n", text=True, timeout=10)
        anchor = "ReadingPosition { chapter: Some(1), byte_offset: 439 }"
        events = [line for line in output.splitlines() if " ReadingPosition " in line]
        history = state / "statistics" / f"{position.stem}.txt"
        if (events != [f"{position.stem} Open {anchor}", f"{position.stem} Close {anchor}",
                       f"Last passage {anchor}"] or durable() != saved
                or (state / "screen.pgm").read_bytes() != expected
                or int(history.read_text().split()[3], 16) != 1):
            raise AssertionError(f"{profile}: interrupted restart lost passage or settings\n{output}")
    print(f"{profile} filesystem: Sans, spacing and exact passage survived interrupted restart")


def install_dictionary(state, slot, definitions, *, exact=False):
    # StarDict order for this pair puts the ASCII initial before the accented one.
    words = ("Reader’s", "ÉCOLE") if exact else ("reader's", "école")
    index, data = bytearray(), bytearray()
    for word, definition in zip(words, definitions):
        body = definition.encode()
        index.extend(word.encode() + b"\0" + struct.pack(">II", len(data), len(body)))
        data.extend(body)
    (state / f"{slot}.dict").write_bytes(data)
    (state / f"{slot}.idx").write_bytes(index)
    (state / f"{slot}.ifo").write_text(
        "StarDict's dict ifo file\nversion=3.0.0\n"
        f"bookname={slot}\nwordcount=2\nidxfilesize={len(index)}\nsametypesequence=m\n",
        encoding="utf-8",
    )


def verify_dictionary(executable, profile):
    with tempfile.TemporaryDirectory(prefix="sinopia-kindle-dictionary-") as temp:
        books, state = Path(temp) / "books", Path(temp) / "state"
        books.mkdir()
        # A real turn leaves a saved passage beginning with both query spellings.
        with zipfile.ZipFile(EPUB) as source, zipfile.ZipFile(books / "school.epub", "w") as book:
            for entry in source.infolist():
                data = source.read(entry)
                if entry.filename == "OPS/text/part 2.xhtml":
                    data = data.replace(b"The Green Buoy", "ÉCOLE Reader’s".encode())
                book.writestr(entry, data)

        command = [executable, profile, books, state]
        screen = state / "screen.pgm"

        def render(keys):
            subprocess.check_output(command, input="\n".join(keys.split()), text=True, timeout=10)
            return screen.read_bytes()

        def durable():
            # Visible time can advance on Open/Close. Compare all files while hidden below.
            return {p: data for p, data in records(state).items() if p.parts[0] != "statistics"}

        page = render("select right menu right select")
        position, = state.glob("*.position")
        if position.read_bytes() != b"2:1:0":
            raise AssertionError("expected a saved passage at the start of chapter two")
        first = ("Belonging to a reader.", "A school.")
        second = ("Of the person reading this story.", "A place to study together.")
        # Generate independent reference frames with a single exact-match set.
        # Two distinct results per word rule out a shared missing-word message.
        lookup = "select up down select"
        install_dictionary(state, "dictionary", first, exact=True)
        first_school = render(lookup + " select")
        first_reader = render(lookup + " down select")
        install_dictionary(state, "dictionary", second, exact=True)
        school = render(lookup)
        reader = render(lookup + " down")
        second_school = render(lookup + " select")
        second_reader = render(lookup + " down select")
        if len({page, school, reader, first_school, first_reader, second_school, second_reader}) != 7:
            raise AssertionError(f"{profile}: exact dictionary references are indistinguishable")

        install_dictionary(state, "dictionary", first)
        install_dictionary(state, "dictionary2", second)
        saved = durable()
        if (render(lookup + " select select") != first_school
                or render(lookup + " select down select") != first_reader):
            raise AssertionError(f"{profile}: first slot did not resolve ÉCOLE and Reader’s")

        def check_exit(process, visits):
            output = exit_reader(process)
            anchor = "ReadingPosition { chapter: Some(1), byte_offset: 0 }"
            causes = ["Open"] + ["Hidden", "Shown"] * visits + ["Hidden", "Close"]
            expected = [f"{position.stem} {cause} {anchor}" for cause in causes]
            events = [line for line in output.splitlines() if " ReadingPosition " in line]
            if events != expected + [f"Last passage {anchor}"] or durable() != saved:
                raise AssertionError(f"{profile}: dictionary changed the passage or saves\n{output}")

        choose_second = "up\ndown\nselect\ndown\nselect\n"
        with reader_process(command) as process:
            show_page(process, screen, "select\n", page, "the saved reading page")
            show_page(process, screen, choose_second, school, "slot two's first word")
            hidden = records(state)
            show_page(process, screen, "down\n", reader, "Reader’s")
            show_page(process, screen, "select\n", second_reader, "slot two's reader's entry")
            show_page(process, screen, "select\n", reader, "the same second word")
            show_page(process, screen, "up\n", school, "ÉCOLE")
            show_page(process, screen, "select\n", second_school, "slot two's école entry")
            if records(state) != hidden:
                raise AssertionError("lookup wrote state while the reader was hidden")
            show_page(process, screen, "back\n", page, "the original passage")
            check_exit(process, 1)

        # Keep the first slot discoverable but break UTF-8 in its first index record.
        index = state / "dictionary.idx"
        index.write_bytes(b"\xff" + index.read_bytes()[1:])
        saved = durable()
        damaged = render(lookup + " select")
        if damaged in (page, school, first_school, second_school):
            raise AssertionError("a damaged index did not produce a distinct panel")
        with reader_process(command) as process:
            show_page(process, screen, "select\n", page, "the reopened passage")
            show_page(process, screen, "up\ndown\nselect\nselect\n", damaged, "bad slot guidance")
            show_page(process, screen, "back\n", page, "dismissal after a bad index")
            show_page(process, screen, choose_second + "select\n", second_school, "working slot")
            show_page(process, screen, "back\n", page, "the passage after recovery")
            check_exit(process, 2)
    print(f"{profile} filesystem: Unicode, repeated lookups and damaged slot recovery passed")


if __name__ == "__main__":
    for panel in PANELS:
        for encoding in ("gray8", "mono1"):
            verify(*panel, encoding)
    library = build_library()
    for panel in PANELS:
        verify_library(library, *panel)
        verify_suspend(library, panel[0], panel[3])
        verify_typography(library, *panel)
        verify_dictionary(library, panel[0])
    subprocess.run([sys.executable, "-B", Path(__file__).with_name("verify_device.py")], check=True)
