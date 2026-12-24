//! Match EpubShelf's recent.ids format without its eager directory scan.
//! Persist only four BookIds, never paths, titles or a second resume record.
use alloc::string::String;
use core::fmt::Write;
use sinopia_core::BookId;
use sinopia_storage::fat;
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Recent([Option<BookId>; 4]);

impl Recent {
    fn decode(value: &str) -> Option<Self> {
        let (chunks, tail) = value.as_bytes().as_chunks::<16>();
        let mut recent = Self::default();
        if chunks.is_empty() || !tail.is_empty() || chunks.len() > recent.0.len() {
            return None;
        }
        for (i, chunk) in chunks.iter().enumerate() {
            let id = BookId::from_key(core::str::from_utf8(chunk).ok()?)?;
            if recent.contains(id) {
                return None;
            }
            recent.0[i] = Some(id);
        }
        Some(recent)
    }

    pub(super) fn contains(&self, id: BookId) -> bool {
        self.0.contains(&Some(id))
    }

    pub(super) fn has_other(&self, selected: Option<BookId>) -> bool {
        self.0.iter().flatten().any(|&id| Some(id) != selected)
    }

    fn promote(&mut self, id: BookId) {
        let index = self
            .0
            .iter()
            .position(|&v| v == Some(id))
            .unwrap_or(self.0.len() - 1);
        self.0[..=index].rotate_right(1);
        self.0[0] = Some(id);
    }

    pub(super) fn load(root: &Path, current: Option<BookId>) -> io::Result<Self> {
        let mut recent = fat::load(&record(root)?, Self::decode)?.unwrap_or_default();
        // A card from an earlier build may only have a retained selection.
        if let Some(id) = current {
            recent.promote(id);
        }
        Ok(recent)
    }
}

fn record(root: &Path) -> io::Result<PathBuf> {
    let path = root.join("Sinopia/recent.ids");
    #[cfg(not(target_os = "espidf"))]
    {
        super::super::check_state_paths(root)?;
        for p in [&path, &path.with_extension("bak")] {
            match p.symlink_metadata() {
                Ok(m) if m.is_file() => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
                Err(e) => return Err(e),
            }
        }
    }
    Ok(path)
}

pub(super) fn remember(root: &Path, previous: Option<BookId>, id: BookId) -> io::Result<()> {
    let path = record(root)?;
    let mut recent = fat::load(&path, Recent::decode)?.unwrap_or_default();
    let before = recent.0;
    if let Some(previous) = previous {
        recent.promote(previous);
    }
    recent.promote(id);
    if recent.0 == before {
        return Ok(());
    }
    let mut value = String::with_capacity(64);
    for book in recent.0.iter().flatten() {
        write!(value, "{book}").unwrap();
    }
    fat::save(&path, &value, Recent::decode)
}
