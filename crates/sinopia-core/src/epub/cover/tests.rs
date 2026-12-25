use super::*;
use crate::{Epub, EpubLimits, Frame, Input, Publication, ReadAt, TextReader, TextStyle};
use alloc::{format, rc::Rc, vec};
use core::{cell::Cell, ops::Range};

const FONT: &[u8] = include_bytes!("../../../tests/fixtures/LiberationSerif-Regular.ttf");
const LEGACY: &str = "<meta content='art' name='cover'/>";
const ITEM: &str = "<item id='art' media-type='image/jpeg' href='../art/a%20b.jpg'/>";
const MODERN: &str = "<item id='art' properties='other cover-image' media-type='image/jpeg' href='../art/a%20b.jpg'/>";

// A one-pixel grayscale JPEG with a comment large enough to exercise the
// sliding inflater. The complete file ends on an exact block boundary.
fn jpeg() -> Vec<u8> {
    let mut data = vec![0xff, 0xd8, 0xff, 0xe0, 0, 16];
    data.extend_from_slice(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    data.extend([0xff, 0xdb, 0, 67, 0]);
    data.extend([1; 64]);
    data.extend([0xff, 0xc0, 0, 11, 8, 0, 1, 0, 1, 1, 1, 0x11, 0]);
    for table in [0, 16] {
        data.extend([0xff, 0xc4, 0, 20, table, 1]);
        data.extend([0; 16]);
    }
    let scan = [0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0, 63, 0xff, 0xd9];
    let end = 10 * BLOCK - scan.len();
    data.extend([0xff, 0xfe]);
    data.extend(((end - data.len()) as u16).to_be_bytes());
    data.resize(end, b'X');
    data.extend(scan);
    data
}

const IMAGE: &str = "OPS/art/a b.jpg";

// Use real local headers, a central directory and CRCs. Put the image
// before the chapter so even the ZIP footer scan cannot touch its bytes.
fn fixture(meta: &str, manifest: &str, art: &[u8], deflate: bool) -> (Vec<u8>, Range<usize>) {
    archive(meta, manifest, art, deflate, "OPS/fonts/obfuscated.ttf")
}

fn archive(
    meta: &str,
    manifest: &str,
    art: &[u8],
    deflate: bool,
    encrypted: &str,
) -> (Vec<u8>, Range<usize>) {
    let opf = format!("<package><metadata><creator>A &amp; B</creator>{meta}</metadata>
        <manifest>{manifest}<item id='c' media-type='application/xhtml+xml' href='chapter.xhtml'/></manifest>
        <spine><itemref idref='c'/></spine></package>");
    let chapter = format!("<html><body><p>{}</p></body></html>", "sea ".repeat(1024));
    let encryption = format!("<encryption><CipherReference URI='{encrypted}'/></encryption>");
    let mut file = Vec::new();
    let mut directory = Vec::new();
    let mut payload = 0..0;
    let entries = [
        (IMAGE, art),
        ("META-INF/container.xml", b"<container><rootfiles><rootfile full-path='OPS/pkg/book.opf'/></rootfiles></container>"),
        ("OPS/pkg/book.opf", opf.as_bytes()),
        ("META-INF/encryption.xml", encryption.as_bytes()),
        ("OPS/pkg/chapter.xhtml", chapter.as_bytes()),
    ];
    for (name, source) in entries {
        let offset = file.len();
        let compress = deflate && name == IMAGE;
        let packed;
        let data = if compress {
            packed = miniz_oxide::deflate::compress_to_vec(source, 6);
            packed.as_slice()
        } else {
            source
        };
        file.extend_from_slice(b"PK\x03\x04\x14\0\0\0");
        file.extend([if compress { 8 } else { 0 }, 0, 0, 0, 0, 0]);
        file.extend(crc32fast::hash(source).to_le_bytes());
        file.extend((data.len() as u32).to_le_bytes());
        file.extend((source.len() as u32).to_le_bytes());
        file.extend((name.len() as u16).to_le_bytes());
        file.extend([0; 2]);
        directory.extend_from_slice(b"PK\x01\x02\x14\0");
        directory.extend_from_slice(&file[offset + 4..]);
        directory.extend([0; 10]);
        directory.extend((offset as u32).to_le_bytes());
        directory.extend_from_slice(name.as_bytes());
        file.extend_from_slice(name.as_bytes());
        if name == IMAGE {
            payload = file.len()..file.len() + data.len();
        }
        file.extend_from_slice(data);
    }
    let start = file.len();
    file.extend_from_slice(&directory);
    file.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    file.extend((entries.len() as u16).to_le_bytes().repeat(2));
    file.extend((directory.len() as u32).to_le_bytes());
    file.extend((start as u32).to_le_bytes());
    file.extend([0; 2]);
    (file, payload)
}

struct Trace<'a> {
    bytes: &'a [u8],
    range: Range<usize>,
    read: &'a Cell<usize>,
}

impl ReadAt for Trace<'_> {
    type Error = &'static str;
    fn size(&self) -> Result<u64, Self::Error> {
        Ok(self.bytes.len() as u64)
    }
    fn read_exact_at(&self, at: u64, out: &mut [u8]) -> Result<(), Self::Error> {
        let start = at as usize;
        assert!(out.len() <= BLOCK);
        if start < self.range.end && start + out.len() > self.range.start {
            self.read.set(self.read.get() + out.len());
        }
        self.bytes.read_exact_at(at, out).map_err(|_| "read failed")
    }
}

#[test]
fn jpeg_is_lazy_capped_and_independent_of_position_and_identity() {
    let image = jpeg();
    let frame = Frame::new(240, 320, 76800).unwrap();
    let (plain, _) = fixture("", ITEM, &image, false);
    let id = Publication::open(plain.as_slice()).unwrap().book_id();
    for (meta, item, compressed) in [
        (LEGACY, ITEM, false),
        ("", MODERN, true),
        (LEGACY, MODERN, true),
    ] {
        let (bytes, range) = fixture(meta, item, &image, compressed);
        let read = Cell::new(0);
        let expected = range.len();
        let trace = Trace {
            bytes: &bytes,
            range,
            read: &read,
        };
        let book = Publication::with_limits(trace, EpubLimits::embedded()).unwrap();
        let mut reader =
            TextReader::from_publication(Rc::new(book), 0, FONT, &frame, TextStyle::new(20))
                .unwrap();
        assert_eq!(reader.author(), Some("A & B"));
        assert!(reader.try_turn(Input::Next).unwrap());
        let anchor = reader.position();
        let page = reader.page_range();
        assert_eq!(reader.cover_jpeg(0), None);
        assert_eq!(reader.cover_jpeg(image.len() - 1), None);
        assert_eq!(read.get(), 0);
        assert_eq!(
            reader.cover_jpeg(image.len()).as_deref(),
            Some(image.as_slice())
        );
        assert_eq!(read.get(), expected);
        assert_eq!(reader.position(), anchor);
        assert_eq!(reader.page_range(), page);
        assert_eq!(reader.book_id(), id);
        assert!(reader.try_turn(Input::Next).unwrap());
        assert_eq!(read.get(), expected);
        assert!(reader.cover_jpeg(image.len()).is_some());
        assert_eq!(read.get(), 2 * expected);
    }
}

#[test]
fn bad_or_ambiguous_art_is_optional() {
    let image = jpeg();
    let broken = |bytes: &[u8]| {
        let book = Publication::open(bytes).unwrap();
        assert_eq!(book.cover_jpeg(image.len()), None);
        assert!(book.open_chapter(0).unwrap().is_some());
    };
    for (meta, item) in [
        ("", ITEM),
        ("<meta name='cover' content='else'/>", MODERN),
        ("<meta name='cover'/>", MODERN),
        (LEGACY, &ITEM.replace("image/jpeg", "image/png")),
        (LEGACY, &ITEM.replace("a%20b.jpg", "missing.jpg")),
        (
            LEGACY,
            &ITEM.replace("../art/a%20b.jpg", "https://invalid/cover.jpg"),
        ),
        (
            "",
            &format!("{MODERN}{}", MODERN.replace("id='art'", "id='other'")),
        ),
        (
            &format!("<meta name='cover' content='{}'/>", "x".repeat(257)),
            MODERN,
        ),
    ] {
        broken(&fixture(meta, item, &image, false).0);
    }
    broken(&fixture("", MODERN, b"not a JPEG", true).0);
    broken(&fixture("", MODERN, &image[..image.len() - 2], false).0);
    broken(&archive("", MODERN, &image, false, "OPS/art/a%20b.jpg").0);
    let (mut bytes, _) = fixture("", MODERN, &image, false);
    bytes[0] = 0; // bad cover local header
    broken(&bytes);
    for deflate in [true, false] {
        let (mut bytes, range) = fixture("", MODERN, &image, deflate);
        bytes[range.start + range.len() / 2] ^= 1;
        broken(&bytes);
    }
}

#[test]
fn reading_paths_keep_priority_under_the_package_string_cap() {
    let (bytes, _) = fixture(LEGACY, ITEM, &jpeg(), false);
    let required = "A & B".len()
        + "art../art/a%20b.jpg".len()
        + "cchapter.xhtml".len()
        + "c".len()
        + "OPS/pkg/chapter.xhtml".len();
    for extra in [0, IMAGE.len() - 1, IMAGE.len()] {
        let limits = EpubLimits {
            metadata_string_bytes: required + extra,
            ..EpubLimits::embedded()
        };
        let book = Publication::with_limits(bytes.as_slice(), limits).unwrap();
        assert!(book.open_chapter(0).unwrap().is_some());
        assert_eq!(book.cover_jpeg(65536).is_some(), extra == IMAGE.len());
    }
}

#[test]
fn eager_books_and_plain_text_have_no_backing_art() {
    let frame = Frame::new(240, 320, 76800).unwrap();
    let style = TextStyle::new(20);
    let (bytes, _) = fixture("", MODERN, &jpeg(), true);
    let eager =
        TextReader::from_epub(Rc::new(Epub::load(&bytes).unwrap()), FONT, &frame, style).unwrap();
    assert_eq!(eager.author(), Some("A & B"));
    assert_eq!(eager.cover_jpeg(65536), None);
    let plain = TextReader::new("text", FONT, &frame, style).unwrap();
    assert_eq!(plain.author(), None);
    assert_eq!(plain.cover_jpeg(65536), None);
}
