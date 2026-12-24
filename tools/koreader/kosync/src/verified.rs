//! Import manual client captures. An XPointer is an opaque lookup key.
//! Only a human with the matching KOReader build can attest to its meaning.
use crate::{Document, Evidence, Passage, Passages};
use sinopia_core::{BookId, EpubLimits, Publication, ReadAt, ReadingPosition, xpointer};
use std::{
    fmt,
    io::{self, Read},
};

const MAX_BYTES: usize = 64 * 1024;
const MAX_ROWS: usize = 256;
const MAX_POINTER: usize = 1024;
const MAX_EXCERPT: usize = 512;
const PREFIX: &str = "sinopia-kosync\t1\tclient-verified\t";
const COLUMNS: &str = "chapter\tbyte\txpointer\texcerpt";

/// Row errors carry a one-based line number. Never echo untrusted file contents.
#[derive(Debug, PartialEq, Eq)]
pub enum MapError {
    Read(io::ErrorKind),
    Allocation,
    TooLarge,
    Encoding,
    Header,
    WrongBook,
    WrongDocument,
    Publication,
    Empty,
    InvalidRow(usize),
    DuplicatePointer(usize),
    DuplicatePosition(usize),
    InvalidAnchor(usize),
    ExcerptMismatch(usize),
}

impl fmt::Display for MapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(kind) => write!(f, "could not read passage map ({kind})"),
            Self::Allocation => f.write_str("could not allocate passage map"),
            Self::TooLarge => f.write_str("passage map exceeds 64 KiB or 256 rows"),
            Self::Encoding => f.write_str("passage map must be UTF-8"),
            Self::Header => f.write_str("expected a client-verified version 1 passage map"),
            Self::WrongBook => f.write_str("passage map BookId does not match this EPUB"),
            Self::WrongDocument => f.write_str("passage map fingerprint does not match this EPUB"),
            Self::Publication => f.write_str("could not read the EPUB or a mapped chapter"),
            Self::Empty => f.write_str("passage map contains no captures"),
            Self::InvalidRow(n) => write!(f, "invalid passage map row on line {n}"),
            Self::DuplicatePointer(n) => write!(f, "repeated XPointer on line {n}"),
            Self::DuplicatePosition(n) => write!(f, "repeated source position on line {n}"),
            Self::InvalidAnchor(n) => write!(f, "invalid chapter or byte on line {n}"),
            Self::ExcerptMismatch(n) => write!(f, "excerpt differs from the EPUB on line {n}"),
        }
    }
}

impl std::error::Error for MapError {}

struct Row<'a> {
    line: usize,
    chapter: u32,
    byte: u64,
    pointer: &'a str,
    excerpt: &'a str,
}

fn row(line: usize, text: &str) -> Result<Row<'_>, MapError> {
    let invalid = MapError::InvalidRow(line);
    let mut fields = text.split('\t');
    let (Some(chapter), Some(byte), Some(pointer), Some(excerpt), None) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return Err(invalid);
    };
    let decimal = |s: &str| {
        !s.is_empty() && (s == "0" || !s.starts_with('0')) && s.bytes().all(|b| b.is_ascii_digit())
    };
    if !decimal(chapter)
        || !decimal(byte)
        || pointer.len() > MAX_POINTER
        || !pointer
            .strip_prefix('/')
            .is_some_and(|path| path.split('/').all(|part| !part.is_empty()))
        || pointer.chars().any(|c| c.is_control() || c.is_whitespace())
        || excerpt.len() > MAX_EXCERPT
        || excerpt.trim().is_empty()
        || excerpt
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(invalid);
    }
    Ok(Row {
        line,
        chapter: chapter.parse().map_err(|_| MapError::InvalidAnchor(line))?,
        byte: byte.parse().map_err(|_| MapError::InvalidAnchor(line))?,
        pointer,
        excerpt,
    })
}

// Group by chapter so even interleaved captures require one decode per item.
// No entry can receive verified evidence until the entire map has passed.
fn validate(rows: &mut [Row<'_>], book: &Publication<'_>) -> Result<(), MapError> {
    rows.sort_unstable_by_key(|r| r.chapter);
    for group in rows.chunk_by(|a, b| a.chapter == b.chapter) {
        let first = &group[0];
        let chapter = first.chapter as usize;
        if chapter >= book.spine().len() {
            return Err(MapError::InvalidAnchor(first.line));
        }
        let section = book
            .open_chapter(chapter)
            .map_err(|_| MapError::Publication)?
            .ok_or(MapError::InvalidAnchor(first.line))?;
        for row in group {
            let byte = usize::try_from(row.byte).map_err(|_| MapError::InvalidAnchor(row.line))?;
            let suffix = section
                .text()
                .get(byte..)
                .filter(|s| !s.is_empty())
                .ok_or(MapError::InvalidAnchor(row.line))?;
            if !suffix.starts_with(row.excerpt) {
                return Err(MapError::ExcerptMismatch(row.line));
            }
        }
    }
    rows.sort_unstable_by_key(|r| r.line);
    Ok(())
}

fn copy_field(s: &str) -> Result<String, MapError> {
    let mut value = String::new();
    value
        .try_reserve_exact(s.len())
        .map_err(|_| MapError::Allocation)?;
    value.push_str(s);
    Ok(value)
}

/// Read an explicitly attested version 1 TSV for the active immutable EPUB.
///
/// The first line is `sinopia-kosync\t1\tclient-verified\t<BookId>\t<digest>`.
/// The second is `chapter\tbyte\txpointer\texcerpt`. Both indices are zero-based.
/// Use the normalized chapter's UTF-8 bytes and an exact single-line excerpt.
/// The whole file is limited to 64 KiB and 256 captures. See HANDOFF.md.
///
/// Only load trusted manual captures. This validates the local text and both
/// identifiers, but cannot establish that KOReader resolves the supplied
/// pointers. Anyone can write the attestation, so the map's origin matters.
pub fn verified_passages(input: impl Read, epub: &[u8]) -> Result<Passages, MapError> {
    verified_passages_at(input, &epub, EpubLimits::default(), || false)
}

/// Validate a trusted capture file against the same immutable seekable
/// source as the review. Raw prefixes require one chapter at a time under
/// `limits.collected_chapter_bytes`. A failed or cancelled read rejects
/// the whole map. Never fall back to an unverified mapping.
pub fn verified_passages_at(
    input: impl Read,
    source: &impl ReadAt,
    limits: EpubLimits,
    cancelled: impl Fn() -> bool,
) -> Result<Passages, MapError> {
    if cancelled() {
        return Err(MapError::Read(io::ErrorKind::Interrupted));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(MAX_BYTES + 1)
        .map_err(|_| MapError::Allocation)?;
    input
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| MapError::Read(e.kind()))?;
    if bytes.len() > MAX_BYTES {
        return Err(MapError::TooLarge);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| MapError::Encoding)?;
    let mut lines = text.lines();
    let (key, digest) = lines
        .next()
        .and_then(|s| s.strip_prefix(PREFIX))
        .and_then(|s| s.split_once('\t'))
        .ok_or(MapError::Header)?;
    if lines.next() != Some(COLUMNS) {
        return Err(MapError::Header);
    }
    let count = lines.clone().count();
    if count == 0 {
        return Err(MapError::Empty);
    }
    if count > MAX_ROWS {
        return Err(MapError::TooLarge);
    }

    let document =
        Document::fingerprint_at(source, &cancelled).map_err(|_| MapError::Publication)?;
    if document.digest() != digest {
        return Err(MapError::WrongDocument);
    }
    let book = Publication::with_limits(xpointer::bounded(source, &cancelled), limits)
        .map_err(|_| MapError::Publication)?;
    if BookId::from_key(key) != Some(book.book_id()) {
        return Err(MapError::WrongBook);
    }

    let mut rows: Vec<Row<'_>> = Vec::new();
    rows.try_reserve_exact(count)
        .map_err(|_| MapError::Allocation)?;
    for (index, text) in lines.enumerate() {
        let item = row(index + 3, text)?;
        for prior in &rows {
            if prior.pointer == item.pointer {
                return Err(MapError::DuplicatePointer(item.line));
            }
            if (prior.chapter, prior.byte) == (item.chapter, item.byte) {
                return Err(MapError::DuplicatePosition(item.line));
            }
        }
        rows.push(item);
    }
    validate(&mut rows, &book)?;
    drop(book);
    if cancelled() {
        return Err(MapError::Read(io::ErrorKind::Interrupted));
    }

    let mut entries = Vec::new();
    entries
        .try_reserve_exact(count)
        .map_err(|_| MapError::Allocation)?;
    for item in rows {
        entries.push(Passage {
            position: ReadingPosition {
                chapter: Some(item.chapter),
                byte_offset: item.byte,
            },
            pointer: copy_field(item.pointer)?,
            text: copy_field(item.excerpt)?,
            evidence: Evidence::ClientVerified,
        });
    }
    Ok(Passages { document, entries })
}
