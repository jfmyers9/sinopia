//! Shared saved-passage scenario. Two bookmarks share anchors with highlights.
//! The seventh highlight is on a later page on both physical reader profiles.
use sinopia_core::{Publication, ReadingPosition};
use sinopia_device::annotations::{Mark, Marks};
use std::path::Path;

pub fn install(root: &Path, epub: &[u8]) -> Vec<Mark> {
    let book = Publication::open(epub).unwrap();
    let chapter = book.open_chapter(0).unwrap().unwrap();
    let mut store = Marks::load(root, book.book_id()).unwrap();
    for (i, quote) in [
        "The Harbour Bell",
        "the morning the sea went missing",
        "a tin of oil and a piece of toast",
        "the brass teeth of the minute wheel",
        "the harbour bell rang nine times",
        "Nine was the signal for a ship in trouble",
        "The ferry lay on its side in the mud",
    ]
    .into_iter()
    .enumerate()
    {
        let byte_offset = chapter
            .text()
            .find(quote)
            .unwrap_or_else(|| panic!("Missing {quote}")) as u64;
        let start = ReadingPosition {
            chapter: Some(0),
            byte_offset,
        };
        if i == 0 || i == 6 {
            store
                .add(Mark {
                    start,
                    end: None,
                    excerpt: quote.into(),
                })
                .unwrap();
        }
        store
            .add(Mark {
                start,
                end: Some(byte_offset + quote.len() as u64),
                excerpt: quote.into(),
            })
            .unwrap();
    }
    store.entries().to_vec()
}
