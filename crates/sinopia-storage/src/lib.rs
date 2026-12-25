//! Reusable local storage adapters. Select backends with Cargo features.
#![cfg_attr(not(any(feature = "filesystem", feature = "web")), no_std)]

extern crate alloc;

pub mod library;

use alloc::collections::BTreeMap;
use core::convert::Infallible;
use sinopia_core::{BookId, ProgressStore, ReadAt, ReadingPosition};

#[cfg(feature = "filesystem")]
mod filesystem;
#[cfg(feature = "filesystem")]
pub mod font_file;
#[cfg(feature = "filesystem")]
pub use filesystem::{FileCache, FileProgressStore, fat};
#[cfg(feature = "filesystem")]
pub use tinyzip::std_io::{FileReader, ReadSeekReader};

#[cfg(feature = "web")]
mod web;
#[cfg(feature = "web")]
pub use web::{WebCache, WebStorage};

/// Owned archive bytes for hosts such as WASM that cannot borrow the input
/// after the constructor returns.
pub struct MemoryReader(pub alloc::vec::Vec<u8>);

impl ReadAt for MemoryReader {
    type Error = &'static str;

    fn size(&self) -> Result<u64, Self::Error> {
        Ok(self.0.len() as u64)
    }

    fn read_exact_at(&self, at: u64, buf: &mut [u8]) -> Result<(), Self::Error> {
        self.0
            .as_slice()
            .read_exact_at(at, buf)
            .map_err(|_| "short archive read")
    }
}

/// Volatile progress storage for tests and sessions without a durable backend.
#[derive(Default)]
pub struct MemoryProgressStore(BTreeMap<BookId, ReadingPosition>);

impl ProgressStore for MemoryProgressStore {
    type Error = Infallible;

    fn load(&self, book: BookId) -> Result<Option<ReadingPosition>, Self::Error> {
        Ok(self.0.get(&book).copied())
    }

    fn save(&mut self, book: BookId, position: ReadingPosition) -> Result<(), Self::Error> {
        self.0.insert(book, position);
        Ok(())
    }
}

// A small, versioned ASCII record shared by the persistent adapters.
// Ignore malformed or future records.
#[cfg(any(feature = "filesystem", feature = "web", test))]
/// Device progress file payload. The host supplies the book ID separately
/// and validates the decoded anchor in the matching publication.
pub mod record {
    use super::ReadingPosition;
    use alloc::{format, string::String};

    pub fn encode(position: ReadingPosition) -> String {
        let byte = position.byte_offset;
        match position.chapter {
            Some(chapter) => format!("2:{chapter}:{byte}"),
            None => format!("1:-:{byte}"),
        }
    }

    #[cfg(any(feature = "filesystem", feature = "web"))]
    pub fn legacy(value: &str) -> bool {
        value.starts_with("1:") && decode(value).is_some_and(|p| p.chapter.is_some())
    }

    pub fn decode(value: &str) -> Option<ReadingPosition> {
        if value.len() > 33 {
            return None;
        }
        let (version, data) = value.split_once(':')?;
        let (chapter, byte) = data.split_once(':')?;
        if version != "1" && (version != "2" || chapter == "-") {
            return None;
        }
        Some(ReadingPosition {
            chapter: match chapter {
                "-" => None,
                n => Some(n.parse().ok()?),
            },
            byte_offset: byte.parse().ok()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::{Frame, TextReader, TextStyle};

    fn id(text: &str) -> BookId {
        let font = include_bytes!("../tests/fixtures/LiberationSerif-Regular.ttf");
        let panel = Frame::new(480, 800, 384000).unwrap();
        TextReader::new(text, font, &panel, TextStyle::new(24))
            .unwrap()
            .book_id()
    }

    fn exercise(mut store: impl ProgressStore<Error: core::fmt::Debug>) {
        let a = id("Book A");
        let b = id("Book B");
        let first = ReadingPosition {
            chapter: None,
            byte_offset: 2,
        };
        let last = ReadingPosition {
            chapter: Some(123),
            byte_offset: 456,
        };
        assert_eq!(store.load(a).unwrap(), None);
        store.save(a, first).unwrap();
        assert_eq!(store.load(b).unwrap(), None);
        store.save(b, first).unwrap();
        store.save(a, last).unwrap();
        assert_eq!(store.load(a).unwrap(), Some(last));
        assert_eq!(store.load(b).unwrap(), Some(first));
    }

    #[test]
    fn memory_preserves_independent_records() {
        exercise(MemoryProgressStore::default());
    }

    #[test]
    fn record_is_versioned_and_bounded() {
        let position = ReadingPosition {
            chapter: Some(u32::MAX),
            byte_offset: u64::MAX,
        };
        assert_eq!(record::decode(&record::encode(position)), Some(position));
        for value in ["1:2:", "2:-:42", "1:2:4:4", "1:-:-5", "1:4294967296:2"] {
            assert_eq!(record::decode(value), None);
        }
    }

    #[cfg(feature = "filesystem")]
    #[test]
    fn filesystem_reopens_and_handles_damaged_records() {
        use std::{env, fs, time::SystemTime};
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("sinopia-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        exercise(FileProgressStore::new(&dir));
        let store = FileProgressStore::new(&dir);
        let key = id("Book A");
        assert_eq!(store.load(key).unwrap().unwrap().chapter, Some(123));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::write(dir.join(format!("{key}.position")), [0xff; 200]).unwrap();
        assert_eq!(store.load(key).unwrap(), None);
        fs::remove_dir_all(dir).unwrap();
    }
}
