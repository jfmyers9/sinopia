"""Replay the crengine capture, or rebuild crengine offline and compare a fresh run."""

import argparse
from bisect import bisect_right
import csv
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from zipfile import ZipFile

from build import build, checked

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import compat

CURRENT = 20260812
LAYOUTS = [(dom, size) for dom in (CURRENT, 20240114) for size in (24, 32)]
CAPTURE = HERE / "crengine.tsv"
HEADER = "dom\tpx\tkind\tpage\tchapter\tbyte\tpointer\texcerpt"


def expect(actual, expected):
    if actual != expected:
        raise ValueError(f"got {actual!r}, expected {expected!r}")


def positions():
    # Project both candidate spellings onto the exact bytes from Publication.
    # Excerpts stop at text node boundaries, including just after "sea".
    positions = {}
    for chapter in range(3):
        item = compat.Chapter(compat.SAMPLE, chapter)
        for start, end, full, short in item.runs:
            at = start
            text = item.text[start:end].decode()
            for i, char in enumerate(text):
                positions[chapter, at] = (f"{full}.{i}", f"{short}.{i}", text[i:i+28])
                at += len(char.encode())
    expect(len(positions), 1851)
    return positions


def observe(work, dom, size, targets):
    inputs = [xp for full, short, _ in targets.values() for xp in (full, short)]
    output = subprocess.check_output(
        [work / "probe", str(dom), str(size)], cwd=work, env=dict(os.environ, HOME=str(work)),
        input="".join(xp + "\n" for xp in inputs), encoding="utf-8", timeout=60,
    )
    lines = iter(output.splitlines())
    latest, requested, font, count = map(int, next(lines).split("\t"))
    expect((latest, requested, font), (CURRENT, dom, size))
    pages = []
    for i in range(count):
        page, xp, text = next(lines).split("\t")
        expect(int(page), i)
        pages.append((xp, text))

    # Every text character must resolve in both spellings. Verify the snapped
    # bookmark against the independently captured page starts, not the input.
    results = {}
    for pointer, line in zip(inputs, lines, strict=True):
        xp, text, page, snapped, excerpt = line.split("\t")
        expect((snapped, excerpt), pages[int(page)])
        results[pointer] = (xp, text, int(page))
    return pages, results


def check_layout(dom, size, targets, examples, pages, results):
    spelling = 0 if dom == CURRENT else 1
    index = {pair[spelling]: pos for pos, pair in targets.items()}
    nav = ("/body/DocFragment[1]/body/nav/h1/text().0" if spelling else
           "/body[1]/DocFragment[1]/body[1]/nav[1]/h1[1]/text()[1].0")
    expect(pages[0], (nav, "Contents"))
    starts = []
    for xp, text in pages[1:]:
        pos = index[xp]
        expect(text, targets[pos][2])
        starts.append(pos)
    expect(starts, sorted(set(starts)))
    for ch in range(3):
        offsets = [at for chapter, at in starts if chapter == ch]
        expect(offsets[0], 0)
        compat.sinopia(compat.SAMPLE, ch, offsets)

    def row(kind, page, pos, xp, text):
        return "\t".join(map(str, (dom, size, kind, page, *pos, xp, json.dumps(text, ensure_ascii=False))))

    yield row("page", 0, ("-", "-"), *pages[0])
    for page, pos in enumerate(starts, 1):
        yield row("page", page, pos, *pages[page])

    for pos, pair in targets.items():
        expected = (pair[spelling], pair[2], bisect_right(starts, pos))
        if results is not None:
            for pointer in pair[:2]:
                expect(results[pointer], expected)
        # Retain a small subset of the reverse lookups keyed to synthetic.tsv.
        if (dom, size) == (CURRENT, 24) and pos in examples:
            pointer = examples[pos]
            if pointer not in pair[:2]:
                raise ValueError(f"unexpected synthetic input at {pos}")
            xp, text, page = results[pointer] if results is not None else expected
            yield row("goto", page, pos, xp, text)


def check_unicode(work):
    # A separate generated copy distinguishes scalar offsets from UTF-16 units
    # and grapheme clusters. Do this after capturing the unmodified original.
    text = "\U0001f30ae\u0301sea"
    book = work / compat.SAMPLE.name
    with ZipFile(compat.SAMPLE) as src, ZipFile(book, "w") as dst:
        for name in src.namelist():
            data = src.read(name).replace(b"<em>sea</em>", f"<em>{text}</em>".encode())
            dst.writestr(name, data)
    item = compat.Chapter(book, 0)
    targets = {}
    for i in range(4):
        pos = 54 + len(text[:i].encode())
        targets[pos] = (item.push(pos), item.push(pos, compact=True), text[i:])
    expect(list(targets), [54, 58, 59, 61])
    _, results = observe(work, CURRENT, 24, targets)
    for i, (full, short, excerpt) in enumerate(targets.values()):
        expect(short, f"/body/DocFragment[2]/body/p[1]/em/text().{i}")
        for xp in (full, short):
            expect(results[xp], (full, excerpt, 1))
    print("8 additional reverse lookups passed on the Unicode variant")


def wrapped(output, variant):
    """Synthetic variants. Keep the original capture and book untouched."""
    if variant not in ("wrapped", "nested", "indented"):
        raise ValueError("unknown variant")
    with ZipFile(compat.SAMPLE) as src, ZipFile(output, "w") as dst:
        for entry in src.infolist():
            data = src.read(entry)
            if entry.filename == "OPS/text/part 2.xhtml":
                separator = b"\n  " if variant == "indented" else b"\n"
                expect(data.count(b" need the other key"), 1)
                data = data.replace(b" need the other key", separator + b"need the other key")
                if variant == "nested":
                    data = data.replace(b"<body>", b"<body><div><section>")
                    data = data.replace(b"</body>", b"</section></div></body>")
            if entry.filename == "OPS/package/book.opf" and variant == "nested":
                # Move the non-linear Contents after the second chapter.
                nav = b'<itemref idref="nav" linear="no"/>'
                data = data.replace(nav, b"").replace(
                    b'<itemref idref="p2"/>', b'<itemref idref="p2" linear="yes"/>' + nav)
            dst.writestr(entry, data)


def check_wrapped(work):
    # The real engine must resolve both spellings at the exact suffix.
    # These generated cases are separate from the checked-in observations.
    for variant in ("wrapped", "nested"):
        book = work / compat.SAMPLE.name
        wrapped(book, variant)
        _, text = compat.sinopia(book, 1, [439, 448])
        full = "/body[1]/DocFragment[3]/body[1]"
        short = "/body/DocFragment[3]/body"
        if variant == "nested":
            full = "/body[1]/DocFragment[2]/body[1]/div[1]/section[1]"
            short = "/body/DocFragment[2]/body/div/section"
        targets = {}
        for at, offset, excerpt in [(439, 25, "need the other key.”"), (448, 34, "other key.”")]:
            expect(text[at:].decode().startswith(excerpt), True)
            targets[at] = (f"{full}/p[5]/text()[1].{offset}", f"{short}/p[5]/text().{offset}", excerpt)
        for dom in (CURRENT, 20240114):
            _, results = observe(work, dom, 24, targets)
            for pair in targets.values():
                for pointer in pair[:2]:
                    expect(results[pointer][:2], (pair[0 if dom == CURRENT else 1], pair[2]))
    print("16 additional reverse lookups passed on the wrapped variants")


def run(work):
    targets = positions()
    with (HERE.parent / "synthetic.tsv").open(encoding="utf-8") as source:
        examples = {(int(r["chapter"]), int(r["byte"])): r["pointer"]
                    for r in csv.DictReader(source, delimiter="\t")}
    expect(len(examples), 19)
    expect(examples.keys() - targets.keys(), set())
    saved = CAPTURE.read_text(encoding="utf-8").splitlines()
    rows = [HEADER]
    for dom, size in LAYOUTS:
        if work:
            pages, results = observe(work, dom, size, targets)
        else:
            pages = []
            for line in saved[1:]:
                fields = line.split("\t")
                if fields[:3] == [str(dom), str(size), "page"]:
                    pages.append((fields[6], json.loads(fields[7])))
            results = None
        expect(len(pages), {24: 7, 32: 10}[size])
        rows.extend(check_layout(dom, size, targets, examples, pages, results))
    for actual, expected in zip(rows, saved, strict=True):
        expect(actual, expected)
    print(f"{len(rows)-1} capture rows matched")
    if work:
        print(f"{len(targets)*2*len(LAYOUTS)} crengine reverse lookups passed")
        check_unicode(work)
        check_wrapped(work)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", nargs=2, type=Path, metavar=("ARCHIVE", "XXHASH_HEADER"))
    args = parser.parse_args()
    book = checked(compat.SAMPLE, "fe4ace696b07b5e851b060d67e45d31886cb39747f38393f63963d90584093d2")
    compat.build()
    if not args.engine:
        return run(None)
    font = compat.HERE.parents[1] / "crates/sinopia-fonts/fonts/LiberationSerif-Regular.ttf"
    with TemporaryDirectory() as temp:
        work = Path(temp)
        build(work, *args.engine)
        (work / font.name).write_bytes(checked(
            font, "058ea80864aef09a23f45cbec2bb5400bc3dfbdea01c3f10538a21fcb497fb74"))
        (work / compat.SAMPLE.name).write_bytes(book)
        run(work)


if __name__ == "__main__":
    main()
