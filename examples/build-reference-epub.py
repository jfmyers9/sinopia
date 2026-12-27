"""Build the illustrated reader fixture with two destinations in one XHTML file."""
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile, ZipInfo

base = Path(__file__).with_name("northern-reach")
fixture = base.parent.parent / "platforms/desktop/tests/fixtures/northern-reach.epub"


def html(title, body):
    return f'''<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" lang="en">
<head><title>{title}</title></head>
<body>{body}</body></html>'''


with ZipFile(fixture, "w") as book:
    def add(path, data, method=ZIP_DEFLATED):
        book.writestr(ZipInfo(path), data, compress_type=method)

    add("mimetype", "application/epub+zip", ZIP_STORED)
    add("META-INF/container.xml", '''<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OPS/book.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>''')
    add("OPS/book.opf", '''<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:0287e6df-9c42-463d-a275-35edae800372</dc:identifier>
<dc:title>Northern Reach</dc:title><dc:creator>Sinopia</dc:creator><dc:language>en</dc:language>
<meta property="dcterms:modified">2026-12-26T00:00:00Z</meta></metadata>
<manifest>
<item id="nav" href="nav.xhtml" properties="nav" media-type="application/xhtml+xml"/>
<item id="map" href="images/map.png" media-type="image/png"/>
<item id="coast" href="Text/coast.xhtml" media-type="application/xhtml+xml"/>
<item id="notes" href="Text/notes.xhtml" media-type="application/xhtml+xml"/>
</manifest>
<spine><itemref idref="coast"/><itemref idref="notes"/></spine></package>''')
    add("OPS/nav.xhtml", html("Contents", '''<nav epub:type="toc"><h1>Contents</h1><ol>
<li><a href="Text/coast.xhtml#harbour">The harbour</a></li>
<li><a href="Text/coast.xhtml#ridge">Ridge Road</a></li>
<li><a href="Text/notes.xhtml">Field notes</a></li>
</ol></nav>'''))
    add("OPS/images/map.png", base.with_suffix(".png").read_bytes(), ZIP_STORED)
    add("OPS/Text/coast.xhtml", html("Northern Reach", '''<h1 id="harbour">The harbour</h1>
<p><img src="../images/map.png" alt="Map of the northern coast"/></p>
<p id="bell">At half tide the harbour bell rang twice. I checked the
<a epub:type="noteref" href="notes.xhtml#tide">tide table</a> and put my watch away.</p>
<p>My sister had drawn the map on the back of an envelope. Beside the lighthouse
she had pencilled a small cross. I knew what that meant. As children we had buried
a biscuit tin there, filled with things we thought we might need when we grew up.</p>
<p>The wharf was shorter than I remembered. A boy with a bucket was fishing for
crabs through a gap in the boards. He had caught a green one and was trying
to persuade it to let go of his line.</p>
<p>I took the steps behind the old customs house, counting them under my breath.
There were still forty-three.</p>
<h2 id="ridge">Ridge Road</h2>
<p>From the bend above the saltmarsh I could see the roof of the keeper’s cottage.
Someone had painted it blue. My sister was sitting on the wall outside, eating
an apple, with the tin open on her knees.</p>
<p>Inside lay a compass, a length of string and two tickets for the ferry.
She handed me mine. We could hear the bell again, faintly, from
<a href="#harbour">the harbour</a>.</p>'''))
    add("OPS/Text/notes.xhtml", html("Field notes", '''<h1>Field notes</h1>
<aside id="tide" epub:type="footnote"><p>High water was marked in blue ink.
The ferryman set his bell by the water on the third step of the quay.</p>
<p><a href="coast.xhtml#bell">Return to the bell</a></p></aside>'''))
