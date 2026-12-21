//! Single-writer most-recent list. Four adjacent 16-digit BookIds fit one
//! 64-byte FAT record, including on hosts that cannot replace by rename.
use super::{EpubFiles, publication};
use crate::fat;
use sinopia_core::BookId;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const CAP: usize = 4;
const WIDTH: usize = 16;

fn decode(value: &str) -> Option<Vec<String>> {
    let (chunks, tail) = value.as_bytes().as_chunks::<WIDTH>();
    if chunks.is_empty() || chunks.len() > CAP || !tail.is_empty() {
        return None;
    }
    let mut ids = Vec::with_capacity(CAP);
    for chunk in chunks {
        if !chunk.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        let id = std::str::from_utf8(chunk).ok()?.to_ascii_lowercase();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Some(ids)
}

// The host supplies the state root. Reject links and special files there,
// including a leftover staging link that File::create would otherwise follow.
fn regular_or_missing(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => Ok(()),
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn load(record: &Path) -> io::Result<Vec<String>> {
    regular_or_missing(record)?;
    regular_or_missing(&record.with_extension("bak"))?;
    Ok(fat::load(record, decode)?.unwrap_or_default())
}

pub(super) struct Recent {
    record: PathBuf,
    pub(super) promoted: Vec<PathBuf>,
}

impl Recent {
    pub(super) fn resolve(directory: &Path, state: &Path) -> io::Result<Self> {
        let record = state.join("recent.ids");
        let ids = load(&record).unwrap_or_default();
        let mut matches = [const { None }; CAP];
        let mut remaining = ids.len();
        if remaining > 0 {
            for file in EpubFiles::open(directory)? {
                let path = file?;
                let Ok(book) = publication(&path) else {
                    continue;
                };
                let id = book.book_id().to_string();
                if let Some(rank) = ids.iter().position(|saved| *saved == id)
                    && matches[rank].is_none()
                {
                    matches[rank] = Some(path);
                    remaining -= 1;
                    if remaining == 0 {
                        break;
                    }
                }
            }
        }
        Ok(Self {
            record,
            promoted: matches.into_iter().flatten().collect(),
        })
    }

    pub(super) fn remember(&self, id: BookId) -> io::Result<()> {
        let mut ids = load(&self.record)?;
        let id = id.to_string();
        if ids.first() == Some(&id) {
            return Ok(());
        }
        ids.retain(|saved| *saved != id);
        ids.truncate(CAP - 1);
        ids.insert(0, id);
        fs::create_dir_all(self.record.parent().unwrap())?;
        regular_or_missing(&self.record.with_extension("new"))?;
        fat::save(&self.record, &ids.concat(), decode)
    }
}
