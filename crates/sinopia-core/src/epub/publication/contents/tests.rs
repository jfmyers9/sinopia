use super::*;
use crate::{EpubLimits, epub::compatibility::archive};
use alloc::format;

const CONTAINER: &[u8] =
    b"<container><rootfiles><rootfile full-path='OPS/package.opf'/></rootfiles></container>";
const CHAPTER: &[u8] =
    b"<html><body><h1 id='a'>Start</h1><p>Story</p><h2 id='b'>End</h2></body></html>";

fn book(nav: Option<&str>, ncx: Option<&str>) -> Vec<u8> {
    let nav_item = nav.map_or("", |_| "<item id='nav' href='Nav/toc.xhtml' properties='nav' media-type='application/xhtml+xml'/>");
    let ncx_item = ncx.map_or("", |_| "<item id='other' href='unrelated.ncx' media-type='application/x-dtbncx+xml'/>
        <item id='actual' href='Nav/book.ncx' media-type='application/x-dtbncx+xml; charset=utf-8'/>");
    let package = format!("<package><manifest>{nav_item}{ncx_item}
        <item id='c' href='Text/ch%201.xhtml' media-type='application/xhtml+xml'/>
        <item id='d' href='Text/end.xhtml' media-type='application/xhtml+xml'/>
        <item id='e' href='Text/notes.xhtml' media-type='application/xhtml+xml'/>
        </manifest><spine toc='actual'><itemref idref='c'/><itemref idref='e' linear='no'/><itemref idref='d'/></spine></package>");
    archive(&[
        ("META-INF/container.xml", CONTAINER),
        ("OPS/package.opf", package.as_bytes()),
        ("OPS/Nav/toc.xhtml", nav.unwrap_or_default().as_bytes()),
        ("OPS/Nav/book.ncx", ncx.unwrap_or_default().as_bytes()),
        ("OPS/Text/ch 1.xhtml", CHAPTER),
        ("OPS/Text/end.xhtml", CHAPTER),
        ("OPS/Text/notes.xhtml", CHAPTER),
    ])
}

fn entry(title: &str, chapter: usize, fragment: &str) -> ContentsEntry {
    ContentsEntry {
        title: title.into(),
        chapter,
        fragment: fragment.into(),
    }
}

#[test]
fn separate_destinations_keep_publisher_order_and_chapter_offsets() {
    let zip = book(
        Some(
            "<html xmlns:epub='http://www.idpf.org/2007/ops'><body>
        <nav><a href='../Text/ch%201.xhtml'>Unspecified</a></nav>
        <nav epub:type='page-list'><a href='../Text/end.xhtml'>6</a></nav>
        <nav epub:type='toc'><ol><li><a href='../Text/ch%201.xhtml#a'> A  <em>map</em> &amp;
        notes </a><ol><li><a href='../Text/ch%201.xhtml#b'>Heading two</a></li></ol></li>
        <li><a href='../Text/end.xhtml#caf%C3%A9'><img alt='Café'/></a></li>
        <li><a href='https://example.org/'>Web</a></li>
        <li><a href='../Text/notes.xhtml#off'>Excluded</a></li>
        <li><a href='../../../Text/ch%201.xhtml#escape'>Outside</a></li></ol></nav>
        <nav epub:type='landmarks'><a href='../Text/end.xhtml'>End</a></nav></body></html>",
        ),
        None,
    );
    let publication = Publication::with_limits(zip.as_slice(), EpubLimits::embedded()).unwrap();
    let id = publication.book_id();
    let chapter = publication.open_chapter(0).unwrap().unwrap();
    assert_eq!(
        publication.contents_entries().unwrap(),
        [
            entry("A map & notes", 0, "a"),
            entry("Heading two", 0, "b"),
            entry("Café", 1, "caf%C3%A9")
        ]
    );
    assert_eq!(publication.book_id(), id);
    assert_eq!(
        publication.open_chapter(0).unwrap().unwrap().text(),
        chapter.text()
    );
}

#[test]
fn nested_ncx_uses_the_spine_toc_and_skips_pages() {
    let ncx = "<ncx><navMap>
        <navPoint><navLabel><text>First</text></navLabel><content src='../Text/ch%201.xhtml#a'/>
        <navPoint><navLabel><text>Second</text></navLabel><content src='../Text/ch%201.xhtml#b'/></navPoint>
        </navPoint><navPoint><navLabel><text>Final</text></navLabel><content src='../Text/end.xhtml'/></navPoint>
        </navMap><pageList><pageTarget><navLabel><text>Page 2</text></navLabel>
        <content src='../Text/ch%201.xhtml'/></pageTarget></pageList></ncx>";
    for nav in [None, Some("<html><nav>"), Some("<nav/>")] {
        let zip = book(nav, Some(ncx));
        let publication = Publication::open(zip.as_slice()).unwrap();
        assert_eq!(
            publication.contents_entries().unwrap(),
            [
                entry("First", 0, "a"),
                entry("Second", 0, "b"),
                entry("Final", 1, "")
            ]
        );
    }
    let zip = book(
        Some("<nav role='doc-toc'><a href='../Text/end.xhtml'>EPUB 3</a></nav>"),
        Some(ncx),
    );
    assert_eq!(
        Publication::open(zip.as_slice())
            .unwrap()
            .contents_entries()
            .unwrap(),
        [entry("EPUB 3", 1, "")]
    );
}

#[test]
fn ordinary_spine_and_missing_navigation_are_safe_fallbacks() {
    let zip = book(None, None);
    let publication = Publication::open(zip.as_slice()).unwrap();
    assert!(publication.contents_entries().unwrap().is_empty());
    assert_eq!(publication.spine().len(), 2);
    let sample = include_bytes!("../../../../tests/fixtures/the-tide-clock.epub");
    let book = Publication::open(&sample[..]).unwrap();
    let contents = book.contents_entries().unwrap();
    for (index, chapter) in book.spine().iter().enumerate() {
        assert_eq!(contents[index], entry(&chapter.title, index, ""));
    }
}

#[test]
fn limits_fail_closed_without_truncating_a_list_or_blocking_reading() {
    let link = "<a href='../Text/end.xhtml#x'>X</a>";
    let zip = book(
        Some(&format!("<nav>{}</nav>", link.repeat(MAX_ENTRIES + 1))),
        None,
    );
    let publication = Publication::with_limits(zip.as_slice(), EpubLimits::embedded()).unwrap();
    assert_eq!(publication.contents_entries(), Err(EpubError::Limit));
    assert!(publication.open_chapter(1).unwrap().is_some());

    let long = "🌎".repeat(MAX_LABEL + 1);
    let zip = book(
        Some(&format!(
            "<nav><a href='../Text/end.xhtml#x'>{long}</a></nav>"
        )),
        None,
    );
    let open = |bytes| {
        Publication::with_limits(
            zip.as_slice(),
            EpubLimits {
                metadata_string_bytes: bytes,
                ..EpubLimits::embedded()
            },
        )
        .unwrap()
    };
    assert_eq!(
        open(MAX_LABEL * 4).contents_entries(),
        Err(EpubError::Limit)
    );
    assert_eq!(
        open(MAX_LABEL * 4 + 1).contents_entries().unwrap()[0].title,
        "🌎".repeat(MAX_LABEL)
    );
}
