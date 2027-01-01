"""Exercise real EPUB exports after cargo build --locked -p sinopia.

Set SINOPIA_BIN to verify an installed GUI-enabled Desktop executable.
"""
import os
from pathlib import Path
from subprocess import check_output
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile, ZIP_DEFLATED, ZIP_STORED, ZipInfo

ROOT = Path(__file__).resolve().parents[3]
BIN = os.getenv("SINOPIA_BIN", ROOT / "target/debug/sinopia")
CSS = ".key {font-style: italic; font-weight: bold; text-align: center}"
DIAGRAM = """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 140">
<rect x="0" y="0" width="400" height="140" fill="#e2f0f4"/>
<path d="M0 100 Q95 12 195 80 T400 60 L400 140 H0Z" fill="#265c78"/>
<circle cx="295" cy="38" r="19" fill="#e59139"/>
<text x="14" y="28" font-size="18">Low water</text></svg>"""
MIXED = "<p>Harbour · 港口 · الميناء · बन्दरगाह</p>"
MAP = '<img src="map.png" alt=""/>'
ASSET = '<img src="curve.svg" alt=""/>'
TITLE = '<p class="key">Soundings at dawn</p>'


def book(path, chapters, css=CSS):
    with ZipFile(path, "w") as z:
        def add(name, data, method=ZIP_DEFLATED):
            z.writestr(ZipInfo(name), data, compress_type=method)

        add("mimetype", "application/epub+zip", ZIP_STORED)
        add("META-INF/container.xml", """<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>""")
        manifest = spine = ""
        for index, body in enumerate(chapters):
            manifest += f'<item id="c{index}" href="{index}.xhtml" media-type="application/xhtml+xml"/>'
            spine += f'<itemref idref="c{index}"/>'
            add(f"{index}.xhtml", f"""<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>Soundings</title><link href="text.css" rel="stylesheet" type="text/css"/></head>
<body>{body}</body></html>""")
        map_item = ""
        if any("map.png" in body for body in chapters):
            map_item = '<item id="map" href="map.png" media-type="image/png"/>'
            add("map.png", (ROOT / "examples/northern-reach.png").read_bytes(), ZIP_STORED)
        add("book.opf", f"""<package version="3.0" unique-identifier="id" xmlns="http://www.idpf.org/2007/opf">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">soundings</dc:identifier>
<dc:title>Soundings</dc:title><dc:language>en</dc:language></metadata><manifest>{manifest}
<item id="css" href="text.css" media-type="text/css"/>
{map_item}
<item id="diagram" href="curve.svg" media-type="image/svg+xml"/>
</manifest><spine>{spine}</spine></package>""")
        add("text.css", css)
        add("curve.svg", DIAGRAM)


class Fidelity(unittest.TestCase):
    def export(self, *chapters, css=CSS, args=()):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "sample.epub"
            book(path, chapters, css)
            page = check_output([BIN, path, *args, "--output", "-"])
            self.assertTrue(page.startswith(b"P5\n480 800\n255\n"))
            self.assertEqual(len(page), 384015)
            return page[15:]

    def test_styles_and_mixed_script_diagram(self):
        body = TITLE + DIAGRAM + MIXED
        linked = self.export(body)
        inline = self.export(body.replace('class="key"', 'style="font-style:italic;font-weight:bold;text-align:center"'), css="")
        self.assertEqual(linked, inline)
        self.assertNotEqual(linked, self.export(body, css=""))
        self.assertNotEqual(linked, self.export(TITLE + MIXED))
        self.assertEqual(linked, self.export(TITLE + ASSET + MIXED))
        self.assertGreater(linked.count(79), 1000)

    def test_paragraph_indents_and_scene_spacing_from_linked_css(self):
        body = '<p>Morning</p><p class="later">Evening</p>'
        plain = self.export(body)
        for rule in ["text-indent:1.5em", "margin-top:2em", "padding-block-start:24px"]:
            with self.subTest(rule=rule):
                linked = self.export(body, css=".later {" + rule + "}")
                inline = self.export(body.replace('class="later"', f'style="{rule}"'))
                self.assertTrue(linked == inline)
                self.assertTrue(linked != plain)
        self.assertTrue(self.export(body.replace("</p><p", "</p><p/><p")) != plain)

    def test_empty_alt_and_non_text_spines(self):
        plain = self.export(TITLE + MIXED)
        self.assertNotEqual(self.export(TITLE + MAP + MIXED), plain)
        self.assertEqual(self.export(TITLE + MAP + MIXED, args=("--profile", "x4-pro")),
                         self.export(TITLE + MIXED, args=("--profile", "x4-pro")))
        first = self.export(MAP, ASSET)
        second = self.export(MAP, ASSET, args=("--page", "2"))
        self.assertNotEqual(first, second)
        self.assertEqual(second, self.export(DIAGRAM))
        self.assertEqual(first, self.export(MAP))
        self.assertGreater(len(set(first)), 50)

    def test_remote_and_hidden_images_are_ignored(self):
        skipped = '<img src="https://invalid.example/art.jpg" alt=""/><img hidden="hidden" src="map.png" alt=""/>'
        self.assertEqual(self.export(TITLE + skipped + MIXED), self.export(TITLE + MIXED))


if __name__ == "__main__":
    unittest.main()
