"""One EPUB for X4 daily controls and Web/portable frame comparisons."""
from pathlib import Path
import sys
import zipfile

from simulator import BOOK


def paragraph_book(book):
    # Single line break, ordinary prose, publisher lengths, then three
    # kinds of structural scene breaks. Repeated words give identical ink.
    sample = b"""<body><h1>Harbour</h1><p>Tide<br/>Tide</p><p>Tide</p>
<p style="text-indent:1.5em">Tide</p><p style="text-indent:0">Tide</p>
<p style="margin-top:2em">Tide</p><p/><p>Tide<br/><br/>Tide</p>
<section><p>Tide</p></section></body></html>"""
    with zipfile.ZipFile(BOOK) as src, zipfile.ZipFile(book, "w") as dst:
        for entry in src.infolist():
            data = src.read(entry)
            if entry.filename.endswith("part 1.xhtml"):
                data = data[:data.index(b"<body>")] + sample
            dst.writestr(entry, data)


if __name__ == "__main__":
    paragraph_book(Path(sys.argv[1]))
