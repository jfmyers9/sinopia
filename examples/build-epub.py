"""Rebuild the deterministic EPUB 3 example and refresh the packaged test fixtures."""
from html import escape
from pathlib import Path
from shutil import copyfile
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile, ZipInfo

base = Path(__file__).with_name("the-tide-clock")
title, *paragraphs = base.with_suffix(".txt").read_text(encoding="utf-8").strip().split("\n\n")
sections = [
    ("The Harbour Bell", paragraphs[:3]),
    ("The Green Buoy", paragraphs[3:9]),
    ("The Other Key", paragraphs[9:]),
]


def html(heading, body):
    return f'''<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" lang="en">
<head><title>{heading}</title></head>
<body>{body}</body></html>'''


with ZipFile(base.with_suffix(".epub"), "w") as book:
    def add(path, text, method=ZIP_DEFLATED):
        book.writestr(ZipInfo(path), text, compress_type=method)

    add("mimetype", "application/epub+zip", ZIP_STORED)
    add("META-INF/container.xml", '''<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OPS/package/book.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>''')
    items, spine, links = [], [], []
    for n, (heading, lines) in enumerate(sections, 1):
        href = f"../text/part%20{n}.xhtml"
        items.append(f'<item id="p{n}" href="{href}" media-type="application/xhtml+xml"/>')
        spine.append(f'<itemref idref="p{n}"/>')
        links.append(f'<li><a href="{href}">{heading}</a></li>')
        body = f"<h1>{heading}</h1>" + "".join(f"<p>{escape(s)}</p>" for s in lines)
        body = body.replace("the sea went missing", "the <em>sea</em> went missing")
        add(f"OPS/text/part {n}.xhtml", html(heading, body), ZIP_STORED if n == 1 else ZIP_DEFLATED)
    add("OPS/package/nav.xhtml", html(title, '<nav epub:type="toc"><h1>Contents</h1><ol>' + "".join(links) + "</ol></nav>"))
    add("OPS/package/book.opf", f'''<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:d9a1cc3e-7fda-428e-a188-493fbade048c</dc:identifier>
<dc:title>{title}</dc:title><dc:creator>Sinopia</dc:creator><dc:language>en</dc:language>
<meta property="dcterms:modified">2026-12-20T00:00:00Z</meta></metadata>
<manifest><item id="nav" href="nav.xhtml" properties="nav" media-type="application/xhtml+xml"/>
{"".join(reversed(items))}</manifest>
<spine><itemref idref="nav" linear="no"/>{"".join(spine)}</spine>
</package>''')

# Each published crate can run its tests after unpacking on its own.
root = base.resolve().parent.parent
epub = base.with_suffix(".epub")
for package in ("crates/sinopia-core", "crates/sinopia-storage", "platforms/desktop"):
    copyfile(epub, root / package / "tests/fixtures" / epub.name)
text = base.with_suffix(".txt")
copyfile(text, root / "platforms/desktop/tests/fixtures" / text.name)
