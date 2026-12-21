"""Build disposable inputs outside the measured reader process."""
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile


def book(name, size_kib=64, chapters=1, images=0, padding=0, package_method=ZIP_DEFLATED, title=""):
    with ZipFile(name + ".epub", "x", ZIP_DEFLATED) as archive:
        archive.writestr("mimetype", "application/epub+zip", ZIP_STORED)
        archive.writestr("META-INF/container.xml",
                         '<container><rootfiles><rootfile full-path="book.opf"/>'
                         '</rootfiles></container>')
        items, spine = [], []
        sentence = "The tide was high and the sky was clear. "
        body = (sentence * (size_kib * 1024 // len(sentence) + 1))[:size_kib * 1024]
        for i in range(chapters):
            path = f"{i}.xhtml"
            items.append(f'<item id="c{i}" href="{path}" media-type="application/xhtml+xml"/>')
            spine.append(f'<itemref idref="c{i}"/>')
            archive.writestr(path, f"<html><body><p>{body}</p></body></html>")
        for i in range(images):
            items.append(f'<item id="i{i}" href="images/{i}.png" media-type="image/png"/>')
            archive.writestr(f"images/{i}.png", b"")
        archive.writestr("book.opf",
                         f'<package>{title}<manifest>{" " * padding}{"".join(items)}</manifest>'
                         f'<spine>{"".join(spine)}</spine></package>', package_method)


book("short")
book("long", size_kib=4096)
book("many", chapters=128)
book("manifest", images=2000)
book("padded", padding=240 * 1024)
book("stored", padding=240 * 1024, package_method=ZIP_STORED)
book("oversized", padding=7 * 1024 * 1024)

# Distinct identities catch both a retained catalog and an unbounded ID set.
for count in (10, 1000):
    directory = Path(f"shelf-{count}")
    directory.mkdir()
    for i in range(count):
        book(str(directory / f"{i:04}"), size_kib=1,
             title=f"<metadata><dc:title>Book {i:04}</dc:title></metadata>")
