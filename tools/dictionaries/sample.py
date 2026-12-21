"""Generate two small, original StarDict sets for Sinopia's The Tide Clock."""

import argparse
import os
from pathlib import Path
import struct


WORDS = {
    "the": "A word that points to a particular person, place or thing.",
    "harbour": "Sheltered water where boats can tie up or drop anchor.",
    "bell": "A hollow metal instrument that rings when struck.",
    "tide": "The regular rise and fall of the sea.",
    "buoy": "A floating marker that helps sailors find their way.",
    "clock": "A device that measures and shows the time.",
    "ferry": "A boat that carries people or vehicles across water.",
    "key": "A small tool shaped to fit a particular lock.",
    "reader's": "Belonging to one reader, as in “the reader’s bookmark”.",
    "sea": "A wide stretch of salt water.",
    "tower": "A tall, narrow structure that often rises above nearby roofs.",
    "école": "French for school, a place where pupils learn.",
}

NOTES = {
    "the": "In “the harbour bell”, this word singles out one familiar bell.",
    "harbour": "The place where Nell expects to see the ferry afloat.",
    "bell": "The town’s alarm. Nine rings warn of a ship in trouble.",
    "tide": "The change in sea level that Nell asks her father about.",
    "buoy": "A marker for boats. Nell spots a green one beside a bicycle rack.",
    "clock": "The town timepiece with a secret lock in its face.",
    "key": "The silver tool Nell’s father keeps in a tin of oil.",
    "ladder": "A set of rungs Nell may need to reach the lock.",
    "sea": "The water that has vanished to reveal a road lined with lamps.",
}


def encode(title: str, entries: dict[str, str]) -> dict[str, bytes]:
    """Encode the uncompressed, plain-text StarDict subset read by Sinopia."""
    index = bytearray()
    data = bytearray()
    # Match the reader's ASCII case-insensitive order with a raw byte tiebreak.
    encoded = [(key.encode("utf-8"), text.encode("utf-8")) for key, text in entries.items()]
    for word, definition in sorted(encoded, key=lambda pair: (pair[0].lower(), pair[0])):
        index.extend(word + b"\0")
        index.extend(struct.pack(">II", len(data), len(definition)))
        data.extend(definition)

    info = (
        "StarDict's dict ifo file\n"
        "version=3.0.0\n"
        f"bookname={title}\n"
        f"wordcount={len(entries)}\n"
        f"idxfilesize={len(index)}\n"
        "idxoffsetbits=32\n"
        "author=Sinopia contributors\n"
        "sametypesequence=m\n"
    )
    return {"dict": bytes(data), "idx": bytes(index), "ifo": info.encode("utf-8")}


def generate(directory: Path) -> None:
    if directory.is_symlink():
        raise ValueError("Choose a directory that is not a symbolic link.")
    directory.mkdir(parents=True, exist_ok=True)
    files = {}
    for stem, title, entries in (
        ("dictionary", "Tide Clock Words", WORDS),
        ("dictionary2", "Harbour Notes", NOTES),
    ):
        for extension, contents in encode(title, entries).items():
            path = directory / f"{stem}.{extension}"
            if os.path.lexists(path):
                raise FileExistsError(f"Refusing to overwrite {path}")
            files[path] = contents

    # Check all six names first, then create exclusively even if another
    # writer appeared after the check. Publish metadata after both payloads.
    created = {}
    try:
        for path in sorted(files, key=lambda name: name.suffix == ".ifo"):
            with path.open("xb") as stream:
                created[path] = os.fstat(stream.fileno())
                stream.write(files[path])
    except BaseException:
        for path, original in reversed(created.items()):
            try:
                if os.path.samestat(path.lstat(), original):
                    path.unlink()
            except OSError:
                pass  # Keep the original failure and never clear the directory.
        raise


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output_dir", metavar="OUTPUT_DIR", type=Path)
    directory = parser.parse_args().output_dir
    try:
        generate(directory)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(f"Created dictionary and dictionary2 in {directory}")


if __name__ == "__main__":
    main()
