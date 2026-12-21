//! Shared synthetic positions for the example and protocol tests.
use sinopia_core::ReadingPosition;
use sinopia_kosync::{Document, Evidence, Local, Passage, Passages};
use std::io::Cursor;

pub const BOOK: &[u8] = include_bytes!("../../../examples/the-tide-clock.epub");

pub fn sample() -> (Local, Passages) {
    let document = Document::fingerprint(Cursor::new(BOOK)).unwrap();
    let local = Local {
        document: document.clone(),
        position: ReadingPosition {
            chapter: Some(1),
            byte_offset: 439,
        },
        whole_book_fraction: 0.5625, // arbitrary synthetic whole-book value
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
