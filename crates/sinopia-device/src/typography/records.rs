//! Compatibility baseline for the legacy per-book size record.
use sinopia_core::{BookId, TextStyle, controls::TypeSettings};
use std::{io, path::Path};

pub fn load(_root: &Path, _book: BookId, size: u16) -> TypeSettings {
    TypeSettings {
        font: 0,
        style: TextStyle::new(size),
    }
}

pub fn save(_root: &Path, _book: BookId, _settings: TypeSettings) -> io::Result<()> {
    Ok(())
}
