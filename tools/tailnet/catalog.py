"""Snapshot a selection in share.py's private directory before it starts serving."""

from datetime import datetime, timezone
import json
import os
from pathlib import Path
import stat
import struct
from typing import BinaryIO
from uuid import uuid4
from xml.etree import ElementTree as ET


MAX_BOOK = 64 << 20
MAX_TOTAL = 512 << 20
CHUNK = 64 << 10
EPUB = "application/epub+zip"
# ZIP headers with the timestamp, CRC and other unused fields skipped.
LOCAL = struct.Struct("<4s2xHH8xIIHH")
CENTRAL = struct.Struct("<4s24xHHH12x")
END = struct.Struct("<4s4H2IH")


def _title(path: Path) -> str:
    if path.suffix.lower() != ".epub":
        raise ValueError("select files with the .epub extension")
    # Keep the terminal, XML and Web titles identical. Reject controls,
    # bidi overrides and undecodable filenames before shortening the stem.
    stem = path.stem
    if not stem.isprintable() or not stem.strip():
        raise ValueError("expected a printable EPUB filename")
    return stem.strip().encode("utf-8")[:200].decode("utf-8", "ignore").rstrip()


def _check_epub(book: BinaryIO, size: int) -> None:
    """Check the OCF marker and ZIP directory without inflating any member.

    ZipFile builds an index of every entry. Walk classic ZIP headers instead,
    with the desktop reader's entry limit and at most one ZIP comment in RAM.
    The importing reader validates the package and chapters.
    """
    book.seek(0)
    # EPUB starts with an unencrypted, stored mimetype without an extra field.
    header = book.read(LOCAL.size)
    if len(header) != LOCAL.size:
        raise ValueError("truncated EPUB header")
    signature, flags, method, packed, expanded, name, extra = LOCAL.unpack(header)
    marker = b"mimetype" + EPUB.encode()
    # With a trailing data descriptor (bit 3) the local sizes may be zero.
    if (
        signature != b"PK\x03\x04" or flags & 1 or method != 0
        or (not flags & 8 and (packed != len(EPUB) or expanded != len(EPUB)))
        or name != len(b"mimetype") or extra or book.read(len(marker)) != marker
    ):
        raise ValueError("missing EPUB mimetype")

    tail_size = min(size, END.size + 65535)
    book.seek(size - tail_size)
    tail = book.read(tail_size)
    end = tail.rfind(b"PK\x05\x06")
    if end < 0 or end + END.size > len(tail):
        raise ValueError("missing ZIP directory")
    _, disk, start, count, total, length, offset, comment = END.unpack_from(tail, end)
    if (
        disk or start or count != total or total > 16384
        or end + END.size + comment != len(tail)
        or offset + length != size - comment - END.size
    ):
        raise ValueError("unsupported ZIP directory")

    book.seek(offset)
    required = {b"mimetype", b"META-INF/container.xml"}
    for _ in range(total):
        header = book.read(CENTRAL.size)
        if len(header) != CENTRAL.size:
            raise ValueError("truncated ZIP entry")
        signature, name, extra, note = CENTRAL.unpack(header)
        if signature != b"PK\x01\x02":
            raise ValueError("invalid ZIP entry")
        if book.tell() + name + extra + note > offset + length:
            raise ValueError("invalid ZIP entry size")
        required.discard(book.read(name))
        book.seek(extra + note, os.SEEK_CUR)
    if required or book.tell() != offset + length:
        raise ValueError("invalid EPUB directory")


def _open_source(name: str, flags: int) -> int:
    # A replacement FIFO must not block open before we can check the handle.
    return os.open(name, flags | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0))


def _copy(path: Path, info: os.stat_result, target: Path) -> None:
    def check(current: os.stat_result) -> None:
        if (
            not os.path.samestat(info, current) or current.st_size != info.st_size
            or current.st_mtime_ns != info.st_mtime_ns or current.st_nlink != 1
            or current.st_ctime_ns != info.st_ctime_ns
        ):
            raise ValueError("selected EPUB changed during staging")

    with (
        open(path, "rb", buffering=CHUNK, opener=_open_source) as source,
        target.open("x+b", buffering=CHUNK) as book,
    ):
        check(os.fstat(source.fileno()))
        remaining = info.st_size
        while remaining:
            data = source.read(min(CHUNK, remaining))
            if not data:
                raise ValueError("short EPUB read")
            book.write(data)
            remaining -= len(data)
        if source.read(1):
            raise ValueError("EPUB grew during staging")
        check(os.fstat(source.fileno()))
        check(path.lstat())
        _check_epub(book, info.st_size)


def _opds(entries: list[dict]) -> bytes:
    updated = datetime.now(timezone.utc).isoformat(timespec="seconds")

    def describe(node: ET.Element, title: str) -> None:
        ET.SubElement(node, "id").text = uuid4().urn
        ET.SubElement(node, "title").text = title
        ET.SubElement(node, "updated").text = updated

    feed = ET.Element("feed", xmlns="http://www.w3.org/2005/Atom")
    describe(feed, "Sinopia shared shelf")
    ET.SubElement(ET.SubElement(feed, "author"), "name").text = "Sinopia"
    for item in entries:
        entry = ET.SubElement(feed, "entry")
        describe(entry, item["title"])
        ET.SubElement(
            entry, "link", rel="http://opds-spec.org/acquisition",
            type=EPUB, href=item["path"].removeprefix("/"), length=str(item["bytes"]),
        )
    return ET.tostring(feed, encoding="utf-8", xml_declaration=True)


def stage(books: list[Path], dest: Path) -> dict[str, Path]:
    """Publish only generated routes. The caller removes partial output on failure."""
    if not 1 <= len(books) <= 64:
        raise ValueError("select 1 to 64 EPUB files")
    selected = []
    total = 0
    for path in books:
        title = _title(path)
        info = path.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
            raise ValueError("select regular EPUB files without symbolic or hard links")
        total += info.st_size
        if not 0 < info.st_size <= MAX_BOOK or total > MAX_TOTAL:
            raise ValueError("expected nonempty EPUBs up to 64 MiB each and 512 MiB total")
        selected.append((path, title, info))

    dest = dest.absolute()
    if not stat.S_ISDIR(dest.lstat().st_mode):
        raise ValueError("expected a private staging directory")
    (dest / "books").mkdir(mode=0o700)
    files = {}
    entries = []
    for index, (path, title, info) in enumerate(selected, 1):
        relative = f"books/{index:04d}.epub"
        target = dest / relative
        _copy(path, info, target)
        route = "/" + relative
        files[route] = target
        entries.append({"title": title, "path": route, "bytes": info.st_size})

    shelf = json.dumps({"version": 1, "books": entries}, ensure_ascii=False).encode("utf-8")
    if len(shelf) > 64 << 10:
        raise ValueError("shelf exceeds 64 KiB")
    for name, data in (("shelf.json", shelf), ("opds.xml", _opds(entries))):
        target = dest / name
        with target.open("xb") as output:
            output.write(data)
        files["/" + name] = target
    return files
