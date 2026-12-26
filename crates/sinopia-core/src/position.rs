//! Positions describe the decoded book, independent of font and display size.
use crate::Epub;
use core::fmt;

/// A zero-based EPUB chapter and UTF-8 byte within its normalized text.
/// Publication indices count linear XHTML items, including empty ones.
/// Plain text uses no chapter and counts from the start of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadingPosition {
    pub chapter: Option<u32>,
    pub byte_offset: u64,
}

/// Stable local lookup key for a particular revision of the readable content.
/// FNV-1a is used for identification only. This is not an integrity check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct BookId(pub(crate) u64);

impl BookId {
    /// Match the plain-text reader without laying out the document.
    pub fn for_text(text: &str) -> Self {
        Self::for_source(text, None)
    }

    /// Parse the canonical lowercase local key used by saved records.
    pub fn from_key(key: &str) -> Option<Self> {
        if key.len() != 16
            || !key
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        u64::from_str_radix(key, 16).ok().map(Self)
    }

    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
    }

    const SEED: Self = Self(0xcbf29ce484222325);

    pub(crate) fn publication(domain: &[u8], title: &str, author: &str, count: usize) -> Self {
        let mut id = Self::SEED;
        id.feed(domain);
        for field in [title, author] {
            id.feed(&(field.len() as u64).to_le_bytes());
            id.feed(field.as_bytes());
        }
        id.feed(&(count as u64).to_le_bytes());
        id
    }

    pub(crate) fn for_source(text: &str, epub: Option<&Epub>) -> Self {
        let mut id = if let Some(book) = epub {
            let mut id =
                Self::publication(b"epub", book.title(), book.author(), book.chapters().len());
            for chapter in book.chapters() {
                id.feed(&(chapter.start as u64).to_le_bytes());
            }
            id
        } else {
            let mut id = Self::SEED;
            id.feed(b"text");
            id
        };
        id.feed(text.as_bytes());
        id
    }
}

impl fmt::Display for BookId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

/// Local, per-book position storage. The host chooses where and when to save.
pub trait ProgressStore {
    type Error;

    /// Persistent adapters can opt in to migrating pre-streaming EPUB keys.
    fn has_legacy_epub(&self) -> Result<bool, Self::Error> {
        Ok(false)
    }

    fn load(&self, book: BookId) -> Result<Option<ReadingPosition>, Self::Error>;
    fn save(&mut self, book: BookId, position: ReadingPosition) -> Result<(), Self::Error>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Frame, Input, TextReader, TextStyle, View};

    const FONT: &[u8] = include_bytes!("../tests/fixtures/LiberationSerif-Regular.ttf");
    const SAMPLE: &[u8] = include_bytes!("../tests/fixtures/the-tide-clock.epub");

    #[test]
    fn saved_keys_are_canonical() {
        for id in [BookId(0), BookId(0x123abc), BookId(u64::MAX)] {
            assert_eq!(BookId::from_key(&alloc::format!("{id}")), Some(id));
        }
        for key in [
            "",
            "123abc",
            "+000000000123abc",
            "0000000000123ABC",
            "00000000000123abc",
            "0000000000123ab/",
        ] {
            assert_eq!(BookId::from_key(key), None);
        }
    }

    #[test]
    fn text_resumes_in_a_new_layout_and_validates_saved_bytes() {
        let text = "Été sur la côte. A ship sailed past.\n".repeat(80);
        let big = Frame::new(480, 800, 384000).unwrap();
        let small = Frame::new(340, 420, 384000).unwrap();
        let mut first = TextReader::new(&text[..], FONT, &big, TextStyle::new(24)).unwrap();
        assert_eq!(first.book_id(), BookId::for_text(&text));
        first.handle(Input::Next);
        let saved = first.position();
        assert_eq!(saved.chapter, None);
        assert!(saved.byte_offset > 0);
        let mut next = TextReader::new(&text[..], FONT, &small, TextStyle::new(32)).unwrap();
        assert_eq!(first.book_id(), next.book_id());
        assert!(next.restore_position(saved));
        let range = next.page_range();
        assert!(range.contains(&(saved.byte_offset as usize)));
        assert!(!next.restore_position(ReadingPosition {
            chapter: Some(0),
            ..saved
        }));
        for byte_offset in [1, text.len() as u64, u64::MAX] {
            assert!(!next.restore_position(ReadingPosition {
                byte_offset,
                ..saved
            }));
        }
        assert_eq!(next.page_range(), range);
        let mut empty = TextReader::new("", FONT, &big, TextStyle::new(22)).unwrap();
        assert!(empty.restore_position(empty.position()));
    }

    #[test]
    fn epub_resumes_inside_a_chapter_without_spilling_into_the_next() {
        let panel = Frame::new(340, 420, 384000).unwrap();
        let book = Epub::load(SAMPLE).unwrap();
        let start = book.chapters()[1].start;
        let len = book.chapters()[2].start - start;
        let mut reader =
            TextReader::from_epub(book.into(), FONT, &panel, TextStyle::new(25)).unwrap();
        let chapter = ReadingPosition {
            chapter: Some(1),
            byte_offset: 0,
        };
        assert!(reader.restore_position(chapter));
        assert!(reader.handle(Input::Next));
        let saved = reader.position();
        assert_eq!(saved.chapter, Some(1));
        assert!(saved.byte_offset > 0);
        assert_eq!(
            saved.byte_offset as usize,
            reader.page_range().start - start
        );
        let mut reopened = TextReader::from_epub(
            Epub::open(SAMPLE).unwrap().into(),
            FONT,
            &panel,
            TextStyle::new(18),
        )
        .unwrap();
        assert_eq!(reader.book_id(), reopened.book_id());
        assert!(reopened.restore_position(saved));
        assert!(reopened.page_range().contains(&reader.page_range().start));
        assert!(!reopened.restore_position(ReadingPosition {
            chapter: None,
            ..saved
        }));
        assert!(!reopened.restore_position(ReadingPosition {
            chapter: Some(u32::MAX),
            ..saved
        }));
        assert!(!reopened.restore_position(ReadingPosition {
            byte_offset: len as u64,
            ..saved
        }));
        assert!(reopened.restore_position(chapter));
        assert_eq!(reopened.page_range().start, start);
    }
}
