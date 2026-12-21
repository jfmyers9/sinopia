"""Offline, fixture-specific KOReader ↔ Sinopia experiment. No sync or saves."""
import argparse
from collections import Counter
from hashlib import md5
import os
from pathlib import Path
import posixpath
import re
import shutil
import subprocess
from urllib.parse import unquote
from xml.dom import Node, minidom
from xml.etree import ElementTree
from zipfile import ZipFile, ZipInfo

HERE = Path(__file__).absolute().parent
SAMPLE = HERE.parents[1] / "examples/the-tide-clock.epub"
TARGET = HERE / "target"


def fingerprint(path):
    # LuaJIT lshift(1024, -2) yields 0. Subsequent seeks grow by 4.
    digest = md5(usedforsecurity=False)
    with path.open("rb") as stream:
        for offset in [0] + [1024 << (2 * i) for i in range(11)]:
            stream.seek(offset)
            block = stream.read(1024)
            if not block:
                break
            digest.update(block)
    return digest.hexdigest()


def prepare(directory):
    directory.mkdir(parents=True, exist_ok=True)
    original = directory / SAMPLE.name
    renamed = directory / "renamed.epub"
    repacked = directory / "repacked.epub"
    shutil.copyfile(SAMPLE, original)
    shutil.copyfile(original, renamed)
    # Same entries in the same order, all stored, fixed timestamps and OS.
    with ZipFile(original) as src, ZipFile(repacked, "w") as dst:
        for name in src.namelist():
            entry = ZipInfo(name)
            entry.create_system = 3
            dst.writestr(entry, src.read(name))
    return original, renamed, repacked


def build():
    if os.environ.get("SINOPIA_TEST_PROBE"):
        return
    subprocess.run(
        ["cargo", "build", "--offline", "--locked", "--quiet", "--target-dir", TARGET],
        cwd=HERE, check=True,
    )


def sinopia(path, chapter, offsets=()):
    data = subprocess.check_output(
        [os.environ.get("SINOPIA_TEST_PROBE", TARGET / "debug/sinopia-probe"), path, str(chapter), *map(str, offsets)]
    )
    book_id, text = data.split(b"\n", 1)
    return book_id.decode(), text


def read_xml(book, name):
    if book.getinfo(name).file_size > 65536:
        raise ValueError("outside the small fixture limit")
    return book.read(name)


def spine(book):
    # Count *all* itemrefs for crengine, only linear XHTML for Sinopia.
    container = ElementTree.fromstring(read_xml(book, "META-INF/container.xml"))
    opf = container.find(".//{*}rootfile").attrib["full-path"]
    package = ElementTree.fromstring(read_xml(book, opf))
    items = {item.get("id"): item for item in package.find("{*}manifest")}
    for fragment, ref in enumerate(package.find("{*}spine"), 1):
        item = items[ref.attrib["idref"]]
        if item.get("media-type") != "application/xhtml+xml":
            raise ValueError("only XHTML spine items supported")
        if ref.get("linear") != "no":
            href = unquote(item.attrib["href"])
            yield fragment, posixpath.normpath(posixpath.join(posixpath.dirname(opf), href))


def children(parent, explicit, compact):
    def name(node):
        if node.nodeType == Node.TEXT_NODE:
            return "text()"
        if node.nodeType == Node.ELEMENT_NODE:
            return node.localName
        raise ValueError("unsupported DOM node")

    totals = Counter(map(name, parent.childNodes))
    seen = Counter()
    for node in parent.childNodes:
        tag = name(node)
        seen[tag] += 1
        label = f"{tag}[{seen[tag]}]"
        yield node, explicit + "/" + label, compact + "/" + (tag if totals[tag] == 1 else label)


class Chapter:
    """Replay just one Tide Clock body, retaining only exact character starts."""

    def __init__(self, path, chapter):
        with ZipFile(path) as book:
            items = list(spine(book))
            if not 0 <= chapter < len(items):
                raise ValueError("unknown linear chapter")
            self.fragment, name = items[chapter]
            doc = minidom.parseString(read_xml(book, name))
        self.chapter = chapter
        self.runs = []
        self.text = bytearray()
        explicit = f"/body[1]/DocFragment[{self.fragment}]/body[1]"
        compact = f"/body/DocFragment[{self.fragment}]/body"
        with doc:
            (body,) = doc.getElementsByTagName("body")
            for block, full, short in children(body, explicit, compact):
                if block.localName not in ("h1", "p"):
                    raise ValueError("expected h1 or p")
                if self.text:
                    self.text.extend(b"\n\n")
                self.inline(block, full, short)
        self.text.extend(b"\n")
        self.book_id, normalized = sinopia(path, chapter)
        if self.text != normalized:
            raise ValueError("replay disagrees with Sinopia normalization")

    def inline(self, parent, full, short):
        if parent.hasAttributes():
            raise ValueError("unexpected attributes")
        for node, path, alias in children(parent, full, short):
            if node.nodeType == Node.ELEMENT_NODE and node.localName == "em":
                self.inline(node, path, alias)
            elif node.nodeType == Node.TEXT_NODE:
                # Retain one span per text node. Convert offsets within that
                # node only, keeping adjacent text and emphasis distinct.
                start = len(self.text)
                self.text.extend(node.data.encode())
                self.runs.append((start, len(self.text), path, alias))
            else:
                raise ValueError("unsupported inline content")

    def pull(self, pointer):
        path, _, index = pointer.rpartition(".")
        if not re.fullmatch(r"0|[1-9][0-9]{0,5}", index):
            raise ValueError("expected a text character offset")
        for start, end, full, short in self.runs:
            if path in (full, short):
                text = self.text[start:end].decode()
                if int(index) < len(text):
                    return start + len(text[:int(index)].encode())
                break
        raise ValueError("unknown path or no character at offset")

    def push(self, byte, compact=False):
        for start, end, full, short in self.runs:
            if start <= byte < end:
                if self.text[byte] & 0xC0 == 0x80:
                    raise ValueError("inside a UTF-8 character")
                index = len(self.text[start:byte].decode())
                return f"{short if compact else full}.{index}"
        raise ValueError("no exact source character at this byte")


def locate(path, pointer):
    match = re.match(r"/body(?:\[1\])?/DocFragment\[([1-9][0-9]{0,5})\]/", pointer)
    if match:
        with ZipFile(path) as book:
            for chapter, (fragment, _) in enumerate(spine(book)):
                if fragment == int(match[1]):
                    item = Chapter(path, chapter)
                    return item, item.pull(pointer)
    raise ValueError("non-linear, missing or unsupported fragment")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--prepare", action="store_true")
    action.add_argument("--pointer")
    action.add_argument("--position", nargs=2, type=int, metavar=("CHAPTER", "BYTE"))
    args = parser.parse_args()
    build()
    if args.prepare:
        for path in prepare(TARGET / "books"):
            print(path.name, fingerprint(path), sinopia(path, 0)[0])
        return
    try:
        if args.pointer is not None:
            item, byte = locate(SAMPLE, args.pointer)
        else:
            chapter, byte = args.position
            item = Chapter(SAMPLE, chapter)
        print("Synthetic explicit", item.push(byte))
        print("Synthetic compact ", item.push(byte, compact=True))
        sinopia(SAMPLE, item.chapter, [byte])
        print("Sinopia", item.chapter, byte, repr(item.text[byte:].decode()[:80]))
    except ValueError as error:
        parser.error(f"review manually ({error})")


if __name__ == "__main__":
    main()
