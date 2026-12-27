//! Exercise both public reading paths with actual ZIP entries and CRCs.
use super::*;
use crate::BookId;

pub(super) fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = Vec::new();
    let mut directory = Vec::new();
    for &(name, data) in files {
        let offset = zip.len();
        zip.extend_from_slice(b"PK\x03\x04\x14\0\0\0\0\0\0\0\0\0");
        zip.extend(crc32fast::hash(data).to_le_bytes());
        zip.extend((data.len() as u32).to_le_bytes().repeat(2));
        zip.extend((name.len() as u16).to_le_bytes());
        zip.extend([0; 2]);
        directory.extend_from_slice(b"PK\x01\x02\x14\0");
        directory.extend_from_slice(&zip[offset + 4..]);
        directory.extend([0; 10]);
        directory.extend((offset as u32).to_le_bytes());
        directory.extend_from_slice(name.as_bytes());
        zip.extend_from_slice(name.as_bytes());
        zip.extend_from_slice(data);
    }
    let start = zip.len() as u32;
    zip.extend_from_slice(&directory);
    zip.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    zip.extend((files.len() as u16).to_le_bytes().repeat(2));
    zip.extend((directory.len() as u32).to_le_bytes());
    zip.extend(start.to_le_bytes());
    zip.extend([0; 2]);
    zip
}

const CONTAINER: &str = "<container><rootfiles><rootfile full-path='OPS/book.opf' media-type='application/oebps-package+xml'/></rootfiles></container>";
const OPF: &str = "<package version='3.0'><metadata><dc:title xmlns:dc='http://purl.org/dc/elements/1.1/'>Été</dc:title></metadata>
    <manifest>
      <item id='contents' href='nav.xhtml' properties='nav' media-type='application/xhtml+xml'/>
      <item id='one' href='Text/caf%C3%A9%20%231.xhtml' media-type='application/xhtml+xml'/>
    </manifest>
    <spine><itemref idref='contents' linear='no'/><itemref idref='one'/></spine></package>";
const NAV: &str = "<html><body><nav><ol><li><a href='./Text/café%20%231.xhtml#start'>To <span>sea</span></a></li></ol></nav></body></html>";
const DOC: &str = "<html><body><section><h1 id='start'>Été</h1><p>🌊 <em>sea</em> &amp; sun</p></section></body></html>";

fn book(container: &[u8], package: &[u8], nav: &[u8], body: &[u8]) -> Vec<u8> {
    archive(&[
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", container),
        ("OPS/book.opf", package),
        ("OPS/nav.xhtml", nav),
        ("OPS/Text/café #1.xhtml", body),
    ])
}

#[test]
fn nested_nav_keeps_parts_without_changing_identity_or_spine_titles() {
    let plain = book(
        CONTAINER.as_bytes(),
        OPF.as_bytes(),
        NAV.as_bytes(),
        DOC.as_bytes(),
    );
    let nested = NAV
        .replace("<ol>", "<ol><li><span>Part one</span><ol>")
        .replace("</ol></nav>", "</ol></li></ol></nav>");
    let grouped = book(
        CONTAINER.as_bytes(),
        OPF.as_bytes(),
        nested.as_bytes(),
        DOC.as_bytes(),
    );
    assert_eq!(check(&plain), check(&grouped));
    let streamed = Publication::with_limits(grouped.as_slice(), EpubLimits::embedded()).unwrap();
    assert_eq!(streamed.part(0), Some((0, "Part one")));
    assert_eq!(streamed.part(1), None);
}

fn check(epub: &[u8]) -> BookId {
    let eager = Epub::load(epub).unwrap();
    assert_eq!(eager.title(), "Été");
    assert_eq!(eager.chapters().len(), 1);
    assert_eq!(eager.text(), "Été\n\n🌊 sea & sun\n");
    let streamed = Publication::with_limits(epub, EpubLimits::embedded()).unwrap();
    assert_eq!(streamed.title(), "Été");
    assert_eq!(streamed.spine().len(), 1);
    assert_eq!(streamed.spine()[0].title, "To sea");
    let chapter = streamed.open_chapter(0).unwrap().unwrap();
    assert_eq!(chapter.title(), "Été");
    assert_eq!(chapter.text(), eager.text());
    #[cfg(feature = "sync")]
    {
        let path = "/body/DocFragment[2]/body/section/em/text().0";
        assert_eq!(xpointer::resolve(epub, path), None);
        let path = "/body/DocFragment[2]/body/section/p/em/text().0";
        let pos = crate::ReadingPosition {
            chapter: Some(0),
            byte_offset: 12,
        };
        assert_eq!(xpointer::resolve(epub, path), Some(pos));
        let encoded = xpointer::encode(epub, pos).unwrap();
        assert_eq!(xpointer::resolve(epub, &encoded), Some(pos));
    }
    streamed.book_id()
}

#[test]
fn media_type_spelling_does_not_drop_chapters_or_navigation() {
    let reference = check(&book(
        CONTAINER.as_bytes(),
        OPF.as_bytes(),
        NAV.as_bytes(),
        DOC.as_bytes(),
    ));
    let container = CONTAINER.replace(
        "application/oebps-package+xml",
        " Application/OEBPS-package+xml ",
    );
    for media in [
        "Application/XHTML+XML",
        "application/xhtml+xml; charset=utf-8",
        " Text/HTML ",
    ] {
        let package = OPF.replace("application/xhtml+xml", media);
        let epub = book(
            container.as_bytes(),
            package.as_bytes(),
            NAV.as_bytes(),
            DOC.as_bytes(),
        );
        assert_eq!(check(&epub), reference);
    }
    let other = OPF.replace("application/xhtml+xml", "application/xhtml+xml-other");
    let epub = book(
        CONTAINER.as_bytes(),
        other.as_bytes(),
        NAV.as_bytes(),
        DOC.as_bytes(),
    );
    assert_eq!(Epub::load(&epub).unwrap_err(), EpubError::Empty);
    assert!(matches!(
        Publication::open(&epub[..]),
        Err(EpubError::Empty)
    ));
}

fn utf16(text: &str, little: bool) -> Vec<u8> {
    let bytes = if little {
        u16::to_le_bytes
    } else {
        u16::to_be_bytes
    };
    core::iter::once(0xfeff)
        .chain(text.encode_utf16())
        .flat_map(bytes)
        .collect()
}

#[test]
fn bom_selects_byte_order_independently_for_each_xml_entry() {
    let decl = "<?xml version='1.0' encoding='UTF-16'?>";
    for le in [false, true] {
        let epub = book(
            &utf16(CONTAINER, le),
            &utf16(OPF, !le),
            &utf16(NAV, le),
            &utf16(&format!("{decl}{DOC}"), !le),
        );
        check(&epub);
    }
}

#[test]
fn utf16_streams_across_split_pair_without_collecting_the_chapter() {
    use super::inflate::BLOCK;
    let prefix = "<html><body><p>";
    // BOM, ASCII markup and text, then the first half of 🌊 end block 1.
    let left = "a".repeat(BLOCK / 2 - 2 - prefix.len());
    let right = " 浪".repeat(20_000);
    let doc = utf16(&format!("{prefix}{left}🌊{right}</p></body></html>"), true);
    let epub = book(CONTAINER.as_bytes(), OPF.as_bytes(), NAV.as_bytes(), &doc);
    let expected = format!("{left}🌊{right}\n");
    assert_eq!(Epub::load(&epub).unwrap().text(), expected);
    let mut limits = EpubLimits::embedded();
    limits.chapter_bytes = doc.len();
    let streamed = Publication::with_limits(&epub[..], limits).unwrap();
    assert!(matches!(streamed.open_chapter(0), Err(EpubError::Limit)));
    let mut window = streamed.window(0).unwrap().unwrap();
    assert_eq!(window.section.text(), left);
    loop {
        let text = window.section.text();
        assert!(text.len() <= 3 * BLOCK / 2 + 4);
        assert_eq!(text, &expected[window.base..window.end()]);
        if window.done() {
            assert_eq!(window.end(), expected.len());
            break;
        }
        window.advance(&streamed, window.end()).unwrap();
    }
    limits.chapter_bytes -= 1;
    let too_small = Publication::with_limits(&epub[..], limits).unwrap();
    assert!(matches!(too_small.window(0), Err(EpubError::Limit)));
}

#[test]
fn bytewise_xml_accepts_split_boms_and_rejects_incomplete_or_invalid_units() {
    for le in [false, true] {
        let mut xml = xml::Fragments::default();
        let mut text = String::new();
        for b in utf16("<p>É 🌊 &amp; 🌅</p>", le) {
            xml.feed(&[b], false, |event| {
                if let Event::Text(s) = event {
                    text.push_str(s);
                }
                Ok(())
            })
            .unwrap();
        }
        xml.feed(&[], true, |_| Ok(())).unwrap();
        assert_eq!(text, "É 🌊 & 🌅");
    }
    for tail in [
        &[0][..],
        &[0x00, 0xdc],
        &[0x00, 0xd8],
        &[0x00, 0xd8, 0x20, 0x00],
    ] {
        let mut doc = utf16(DOC, true);
        doc.extend_from_slice(tail);
        let epub = book(CONTAINER.as_bytes(), OPF.as_bytes(), NAV.as_bytes(), &doc);
        assert_eq!(Epub::load(&epub).unwrap_err(), EpubError::Encoding);
        let streamed = Publication::open(&epub[..]).unwrap();
        assert!(matches!(streamed.open_chapter(0), Err(EpubError::Encoding)));
    }
    for bad in [&[0xff][..], &[0xfe, 0xfe]] {
        assert_eq!(
            xml::Fragments::default().feed(bad, true, |_| Ok(())),
            Err(EpubError::Encoding)
        );
    }
}

// Some exporters leave a blank line between the UTF-8 BOM and declaration.
// The incremental reader sees two tokens, while the eager reader sees both.
#[test]
fn epub2_blank_line_before_declaration_preserves_paragraphs() {
    let opf = b"<opf:package xmlns:opf='http://www.idpf.org/2007/opf' version='2.0'>
        <opf:manifest><opf:item id='a' href='Text/caf%C3%A9%20%231.xhtml' media-type='application/xhtml+xml'/></opf:manifest>
        <opf:spine><opf:itemref idref='a'/></opf:spine></opf:package>";
    let doc = "\u{feff}\r\n  <?xml version='1.0' encoding='UTF-8'?>\n\
        <!DOCTYPE html PUBLIC '-//W3C//DTD XHTML 1.1//EN' 'http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd'>\n\
        <html xmlns='http://www.w3.org/1999/xhtml'><body><div><p>On <span>the <i>sea</i></span>.</p>\
        <p>Look<br/>again!</p></div></body></html>";
    let epub = book(CONTAINER.as_bytes(), opf, NAV.as_bytes(), doc.as_bytes());
    let streamed = Publication::open(&epub[..]).unwrap();
    let chapter = streamed.open_chapter(0).unwrap().unwrap();
    assert_eq!(chapter.text(), "On the sea.\n\nLook\nagain!\n");
    assert_eq!(Epub::load(&epub).unwrap().text(), chapter.text());
}
