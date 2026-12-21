//! Shared synthetic positions for the example and protocol tests.
use sinopia_core::{Publication, ReadingPosition};
use sinopia_kosync::{Document, Evidence, Local, Passage, Passages, whole_book_fraction};
use std::io::Cursor;

pub const BOOK: &[u8] = include_bytes!("../../../examples/the-tide-clock.epub");

pub fn fraction(position: ReadingPosition) -> f64 {
    let book = Publication::open(BOOK).expect("bundled EPUB");
    whole_book_fraction(&book, position).expect("valid Tide Clock anchor")
}

pub fn sample() -> (Local, Passages) {
    let document = Document::fingerprint(Cursor::new(BOOK)).unwrap();
    let position = ReadingPosition {
        chapter: Some(1),
        byte_offset: 439,
    };
    let local = Local {
        document: document.clone(),
        position,
        whole_book_fraction: fraction(position),
        modified: 100,
    };
    let entries = include_str!("../synthetic.tsv")
        .lines()
        .skip(1)
        .map(|row| {
            let mut fields = row.split('\t');
            Passage {
                position: ReadingPosition {
                    chapter: Some(fields.next().unwrap().parse().unwrap()),
                    byte_offset: fields.next().unwrap().parse().unwrap(),
                },
                pointer: fields.next().unwrap().into(),
                text: fields.next().unwrap().into(),
                evidence: Evidence::Synthetic,
            }
        })
        .collect();
    (local, Passages { document, entries })
}
