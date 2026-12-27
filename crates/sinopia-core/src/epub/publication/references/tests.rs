use super::*;
use crate::{EpubLimits, epub::compatibility::archive};
use alloc::format;

const CONTAINER: &[u8] =
    b"<container><rootfiles><rootfile full-path='OPS/book.opf'/></rootfiles></container>";
const PACKAGE: &[u8] = br#"<package><metadata><title>Reference book</title></metadata>
    <manifest>
    <item id='a' href='Text/ch.xhtml' media-type='application/xhtml+xml'/>
    <item id='b' href='Notes%20here.xhtml' media-type='application/xhtml+xml'/>
    <item id='png' href='Art/map%201.png' media-type='image/png'/>
    <item id='jpeg' href='Art/plate.jpg' media-type='image/jpeg'/>
    </manifest>
    <spine><itemref idref='a'/><itemref idref='b'/></spine></package>"#;
const NOTES: &[u8] = b"<html><body><p>Intro</p><aside id='n1'><p>Footnote <a href='Text/ch.xhtml#return'>Back</a></p></aside></body></html>";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nencoded";
const JPEG: &[u8] = b"\xff\xd8\xffencoded";

fn fixture(body: &str, image: &[u8], encrypted: bool) -> Vec<u8> {
    let doc = format!("<html><body>{body}</body></html>");
    let mut files = alloc::vec![
        ("META-INF/container.xml", CONTAINER),
        ("OPS/book.opf", PACKAGE),
        ("OPS/Text/ch.xhtml", doc.as_bytes()),
        ("OPS/Notes here.xhtml", NOTES),
        ("OPS/Art/map 1.png", image),
        ("OPS/Art/plate.jpg", JPEG),
        ("OPS/Art/unlisted.png", PNG),
    ];
    if encrypted {
        files.push((
            "META-INF/encryption.xml",
            b"<encryption><CipherReference URI='OPS/Art/map%201.png'/></encryption>",
        ));
    }
    archive(&files)
}

#[test]
fn references_and_anchors_point_into_the_unchanged_normalized_text() {
    let bytes = fixture("<h1 id='one'>First</h1><p>Caf&#xe9; &amp; 🌊   <a href='#caf%C3%A9'>the <em>bay</em></a>         <img alt='A map' src='../Art/map%201.png'/><a epub:type='other noteref' id='return' href='../Notes%20here.xhtml#n1'><sup>1</sup></a></p>
        <a name='legacy'/><h2 xml:id='café'>Second</h2><p>End</p>", PNG, false);
    let book = Publication::open(bytes.as_slice()).unwrap();
    let original = book.open_chapter(0).unwrap().unwrap();
    let text = original.text();
    let refs = book.references(0).unwrap();
    let [link, image, note] = refs.as_slice() else {
        panic!("{refs:?}")
    };
    assert_eq!(link.kind, ReferenceKind::Link);
    assert_eq!(image.kind, ReferenceKind::Image);
    assert_eq!(note.kind, ReferenceKind::Footnote);
    for (r, label) in [(link, "the bay"), (image, "A map"), (note, "1")] {
        assert_eq!(r.label, label);
        assert_eq!(&text[r.start..r.end], label);
    }
    let second = book.follow_reference(0, link).unwrap();
    assert_eq!(second.chapter, Some(0));
    assert_eq!(second.byte_offset as usize, text.find("Second").unwrap());
    assert_eq!(book.fragment_position(0, "legacy"), Ok(second));
    assert_eq!(book.fragment_position(0, "one").unwrap().byte_offset, 0);
    let target = book.follow_reference(0, note).unwrap();
    assert_eq!(target.chapter, Some(1));
    let end = book.open_chapter(1).unwrap().unwrap();
    assert!(end.text()[target.byte_offset as usize..].starts_with("Footnote"));
    let back = book
        .follow_reference(1, &book.references(1).unwrap()[0])
        .unwrap();
    assert_eq!(back.byte_offset as usize, note.start);
    assert_eq!(book.reference_image(0, image, PNG.len()).unwrap(), PNG);
    assert_eq!(
        book.reference_image(1, image, PNG.len()),
        Err(EpubError::Chapter)
    );
    assert!(book.follow_reference(1, note).is_err());
    assert!(book.follow_reference(0, image).is_err());
    assert_eq!(book.open_chapter(0).unwrap().unwrap().text(), text);
    assert_eq!(
        book.book_id(),
        Publication::open(bytes.as_slice()).unwrap().book_id()
    );
}

#[test]
fn zero_width_and_svg_layers_do_not_change_text_or_mask_outer_link() {
    let bytes = fixture("<p>⚓<a href='#start'><img title='Key' src='../Art/map 1.png'/></a> Sea</p>
        <svg><defs><image href='../Art/plate.jpg'/></defs><g><image xlink:href='../Art/plate.jpg'/></g></svg>
        <p id='start'>End</p><svg><image href='../Art/map%201.png'/></svg>",PNG,false);
    let book = Publication::open(bytes.as_slice()).unwrap();
    let refs = book.references(0).unwrap();
    let [link, img, layer, last] = refs.as_slice() else {
        panic!("{refs:?}")
    };
    assert_eq!((img.start, img.end), ("⚓".len(), "⚓".len()));
    assert_eq!(link.label, "Key");
    assert_eq!(link.kind, ReferenceKind::Link);
    assert_eq!(img.kind, ReferenceKind::Image);
    assert_eq!(book.reference_image(0, layer, 256).unwrap(), JPEG);
    assert_eq!(book.reference_image(0, last, 256).unwrap(), PNG);
    let chapter = book.open_chapter(0).unwrap().unwrap();
    assert_eq!(chapter.text(), "⚓ Sea\n\nEnd\n");
    assert_eq!(last.start, chapter.text().len() - 1);
    assert_eq!(last.end, last.start);
}

#[test]
fn unsafe_iris_hidden_content_and_ambiguous_fragments_never_redirect() {
    let bytes = fixture(
        "<p id='same'>One</p><p id='same'>Two</p>
        <p hidden='hidden'><span id='hidden'>Ghost</span><a href='#same'>Link</a></p>
        <a href='https://example.com/book'>URL</a><a href='//example.org'>Other</a>
        <a href='file%3A///etc/passwd'>File</a><a href='../../../traversal'>Bad</a>
        <img src='../../../../OPS/Art/map%201.png'/><img src='../Art/unlisted.png'/>
        <img src='data:image/png;base64,abc'/><a href='#lost'>Dead</a>",
        PNG,
        false,
    );
    let book = Publication::open(bytes.as_slice()).unwrap();
    let refs = book.references(0).unwrap();
    assert_eq!(refs.len(), 1);
    assert!(book.follow_reference(0, &refs[0]).is_err());
    for id in ["same", "hidden", "unknown", "%ff"] {
        assert!(book.fragment_position(0, id).is_err());
    }
}

#[test]
fn malformed_oversized_or_encrypted_media_does_not_interrupt_prose() {
    for (bytes, encrypted, limit, error) in [
        (PNG, false, PNG.len() - 1, EpubError::Limit),
        (JPEG, false, 128, EpubError::Encoding),
        (PNG, true, 128, EpubError::Encrypted),
    ] {
        let data = fixture(
            "<p>Still here</p><img src='../Art/map%201.png'/>",
            bytes,
            encrypted,
        );
        let book = Publication::open(data.as_slice()).unwrap();
        let image = book.references(0).unwrap().pop().unwrap();
        assert_eq!(book.reference_image(0, &image, limit), Err(error));
        assert_eq!(
            book.open_chapter(0).unwrap().unwrap().text(),
            "Still here\n"
        );
    }
}

#[test]
fn long_chapter_streams_past_collection_limit_and_caps_metadata() {
    let text = "Ω".repeat(48 * 1024);
    let data = fixture(
        &format!("<p>{text}</p><p id='end'><a href='#end'>{text}</a></p>"),
        PNG,
        false,
    );
    let book = Publication::with_limits(data.as_slice(), EpubLimits::embedded()).unwrap();
    assert!(matches!(book.open_chapter(0), Err(EpubError::Limit)));
    let link = book.references(0).unwrap().pop().unwrap();
    assert_eq!(link.start, text.len() + 2);
    assert_eq!(link.end, link.start + text.len());
    assert_eq!(link.label.len(), MAX_LABEL);
    assert_eq!(
        book.follow_reference(0, &link).unwrap().byte_offset as usize,
        link.start
    );
    let data = fixture(&"<a href='#n'>n</a>".repeat(MAX_ITEMS + 1), PNG, false);
    let book = Publication::open(data.as_slice()).unwrap();
    assert_eq!(book.references(0), Err(EpubError::Limit));
}

#[test]
fn generated_list_markers_are_outside_the_link_range() {
    let bytes = fixture(
        "<ol start='11'><li><a id='link' href='#link'><span>11. Intro</span></a></li></ol>
        <ul><li><img alt='Map' src='../Art/map%201.png'/></li></ul>",
        PNG,
        false,
    );
    let book = Publication::open(bytes.as_slice()).unwrap();
    let refs = book.references(0).unwrap();
    let section = book.open_chapter(0).unwrap().unwrap();
    let [link, image] = refs.as_slice() else {
        panic!()
    };
    assert_eq!(link.label, "11. Intro");
    assert_eq!(&section.text()[link.start..link.end], "11. Intro");
    assert_eq!(
        book.follow_reference(0, link).unwrap().byte_offset as usize,
        link.start
    );
    assert_eq!(&section.text()[image.start..image.end], "Map");
}

#[test]
fn empty_note_does_not_borrow_the_next_paragraph() {
    let data = fixture(
        "<p><a epub:type='noteref' href='#empty'>1</a></p><aside id='empty'></aside><p>Unrelated</p>",
        PNG,
        false,
    );
    let book = Publication::open(&data[..]).unwrap();
    let refs = book.references(0).unwrap();
    assert!(book.preview_reference(&refs[0], 512).is_err());
}

#[test]
fn preview_stops_at_note_boundary_and_validates_the_whole_document() {
    let data=fixture("<p>before<a role='doc-noteref' href='#n'>1</a>
        <a href='#nested'>ordinary</a><a href='#bad'>broken</a></p>
        <aside epub:type='footnote' id='n'><p>One 🌊</p><p>Two <a href='#nested'>next</a></p></aside>
        <p>Not part of the note</p><p id='nested'>Other</p><p id='bad'>X</p><p id='bad'>Y</p>",PNG,false);
    let book = Publication::open(&data[..]).unwrap();
    let refs = book.references(0).unwrap();
    let preview = book.preview_reference(&refs[0], 512).unwrap();
    assert!(preview.footnote && !preview.truncated);
    assert!(preview.text.starts_with("One 🌊") && preview.text.ends_with("Two next"));
    assert_eq!(
        preview.target,
        Some(book.follow_reference(0, &refs[0]).unwrap())
    );
    assert_eq!(
        book.preview_reference(&preview.links[0], 512).unwrap().text,
        "Other"
    );
    let short = book.preview_reference(&refs[0], 6).unwrap();
    assert!(short.truncated);
    assert_eq!(short.text, "One");
    assert!(book.preview_reference(&refs[2], 512).is_err());
}

#[test]
fn supplemental_endnotes_are_preview_only_and_reject_encryption() {
    let xml=b"<html><body><p>Text<a href='../Notes%20here.xhtml#n1' epub:type='noteref'>1</a></p></body></html>";
    let package = core::str::from_utf8(PACKAGE)
        .unwrap()
        .replace("idref='b'", "idref='b' linear='no'");
    for encrypted in [false, true] {
        let mut files = alloc::vec![
            ("META-INF/container.xml", CONTAINER),
            ("OPS/book.opf", package.as_bytes()),
            ("OPS/Text/ch.xhtml", &xml[..]),
            ("OPS/Notes here.xhtml", NOTES)
        ];
        if encrypted {
            files.push((
                "META-INF/encryption.xml",
                b"<encryption><CipherReference URI='OPS/Notes%20here.xhtml'/></encryption>",
            ));
        }
        let data = archive(&files);
        let book = Publication::open(&data[..]).unwrap();
        assert_eq!(book.spine().len(), 1);
        let note = book.references(0).unwrap().pop().unwrap();
        assert!(book.follow_reference(0, &note).is_err());
        let preview = book.preview_reference(&note, 256);
        if encrypted {
            assert!(matches!(preview, Err(EpubError::Encrypted)));
        } else {
            let preview = preview.unwrap();
            assert_eq!(preview.target, None);
            assert_eq!(preview.text, "Footnote Back");
        }
    }
}

#[test]
fn late_references_remain_addressable_with_a_single_window_and_small_retained_budget() {
    let body = "<a href='#n'>early</a>".repeat(9000)
        + "<a href='../Notes%20here.xhtml#n1' role='doc-noteref'>late</a>";
    let bytes = fixture(&body, PNG, false);
    let book = Publication::with_limits(
        &bytes[..],
        EpubLimits {
            metadata_string_bytes: 4096,
            ..EpubLimits::embedded()
        },
    )
    .unwrap();
    assert!(matches!(book.open_chapter(0), Err(EpubError::Limit)));
    let (base, count, window) = book.reference_window(0, 8999, 0, 2).unwrap();
    assert_eq!((base, count, window.len()), (8999, 9001, 2));
    let late = &window[1];
    assert_eq!(late.label, "late");
    let at = late.start + 1;
    assert_eq!(
        book.page_links(0, at..at + 1, 1).unwrap(),
        core::slice::from_ref(late)
    );
    let (base, count, visible) = book.reference_window(0, 0, at, 8).unwrap();
    assert_eq!((base, count), (9000, 9001));
    assert_eq!(visible, core::slice::from_ref(late));
    let preview = book.preview_reference(late, 128).unwrap();
    assert!(preview.footnote && preview.text.starts_with("Footnote"));
    assert_eq!(
        preview.target,
        Some(book.follow_reference(0, late).unwrap())
    );
    for limit in [0, MAX_ITEMS + 1] {
        assert_eq!(book.reference_window(0, 0, 0, limit), Err(EpubError::Limit));
    }
}

#[test]
fn windows_preserve_source_order_across_wrapped_images() {
    let bytes = fixture(
        "<a href='#n'></a><a href='#n'>start<img alt='aaa' src='../Art/map%201.png'/><img alt='bbb' src='../Art/map%201.png'/><img alt='ccc' src='../Art/map%201.png'/>end</a><a href='#n'>next</a>",
        PNG,
        false,
    );
    let book = Publication::open(&bytes[..]).unwrap();
    let all = book.references(0).unwrap();
    assert_eq!(all.len(), 5);
    assert_eq!(all[0].label, "startaaabbbcccend");
    for i in 0..=all.len() {
        let (first, total, items) = book.reference_window(0, i, 0, 2).unwrap();
        assert_eq!((first, total), (i, 5));
        assert_eq!(items, all[i..(i + 2).min(all.len())]);
    }
    let (first, _, items) = book.reference_window(0, 0, all[3].start, 2).unwrap();
    assert_eq!(first, 0);
    assert_eq!(items, all[..2]);
}

#[cfg(feature = "illustrations")]
#[test]
fn local_svg_is_a_bounded_declared_image() {
    let package = core::str::from_utf8(PACKAGE)
        .unwrap()
        .replace("map%201.png", "graph.svg")
        .replace("image/png", "image/svg+xml");
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg'/>";
    let data = archive(&[
        ("META-INF/container.xml", CONTAINER),
        ("OPS/book.opf", package.as_bytes()),
        (
            "OPS/Text/ch.xhtml",
            b"<html><body><img src='../Art/graph.svg' alt='Diagram'/></body></html>",
        ),
        ("OPS/Notes here.xhtml", NOTES),
        ("OPS/Art/graph.svg", svg),
    ]);
    let book = Publication::open(&data[..]).unwrap();
    let image = book.references(0).unwrap().pop().unwrap();
    assert!(image.is_svg());
    assert_eq!(book.reference_image(0, &image, svg.len()).unwrap(), svg);
    assert_eq!(
        book.reference_image(0, &image, svg.len() - 1),
        Err(EpubError::Limit)
    );
}
