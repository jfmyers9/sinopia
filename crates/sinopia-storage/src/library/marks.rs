//! Per-publication library state, independent of progress and settings.
use crate::fat;
use sinopia_core::BookId;
use std::{io, path::Path};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marks {
    pub favourite: bool,
    pub finished: bool,
}

fn decode(record: &str) -> Option<Marks> {
    match record.as_bytes() {
        [b'1', b' ', a @ b'0'..=b'1', b @ b'0'..=b'1', b'\n'] => Some(Marks {
            favourite: *a == b'1',
            finished: *b == b'1',
        }),
        _ => None,
    }
}

pub fn load(root: &Path, book: BookId) -> io::Result<Marks> {
    Ok(fat::load(&root.join("library").join(format!("{book}.txt")), decode)?.unwrap_or_default())
}

pub fn save(root: &Path, book: BookId, marks: Marks) -> io::Result<()> {
    let dir = root.join("library");
    std::fs::create_dir_all(&dir)?;
    fat::save(
        &dir.join(format!("{book}.txt")),
        &format!(
            "1 {}{}\n",
            u8::from(marks.favourite),
            u8::from(marks.finished)
        ),
        decode,
    )
}
