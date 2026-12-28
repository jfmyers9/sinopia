//! Desktop passages are independent of the device's 32-slot exchange list.
//! Matching uses normalized positions. The device never receives private
//! notes, full quotations, colors or an implicit replacement for a removed row.
mod record;
#[cfg(any(target_os = "macos", test))]
mod recovery;
mod store;
#[cfg(test)]
mod tests;

use sinopia_core::BookId;
use sinopia_device::annotations::{MAX_MARKS, Mark, Marks};
use std::{
    io::{self, ErrorKind::*},
    path::{Path, PathBuf},
};

#[cfg(any(target_os = "macos", test))]
pub(crate) use recovery::{Choice, Recovery};
#[cfg(any(target_os = "macos", test))]
pub(crate) use store::book_ids;
pub(crate) use store::book_ids_while;

pub const MAX_QUOTE_BYTES: usize = 65_536;
pub const MAX_NOTE_BYTES: usize = 4_096;
const MAX_ENTRIES: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Color {
    #[default]
    Yellow,
    Green,
    Blue,
    Pink,
}

impl Color {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Yellow => "Yellow",
            Self::Green => "Green",
            Self::Blue => "Blue",
            Self::Pink => "Pink",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub mark: Mark,
    /// Empty for a bookmark or an imported highlight with only a preview.
    pub quote: String,
    pub note: String,
    pub color: Color,
    pub shared: bool,
}

impl AsRef<Mark> for Entry {
    fn as_ref(&self) -> &Mark {
        &self.mark
    }
}

impl Entry {
    // Reuse the validated, checksummed notebook codec for anonymous
    // shelf results. Each match is independently seekable.
    pub(crate) fn encode_match(&self, id: BookId) -> io::Result<Vec<u8>> {
        record::encode(id, &[], std::slice::from_ref(self))
    }

    pub(crate) fn decode_match(id: BookId, bytes: &[u8]) -> io::Result<Self> {
        let (_, mut entries) = record::decode(id, bytes)?;
        if entries.len() != 1 {
            return Err(InvalidData.into());
        }
        Ok(entries.pop().unwrap())
    }

    fn has_private_data(&self) -> bool {
        !self.note.is_empty() || !self.quote.is_empty() || self.color != Color::default()
    }
}

fn key(mark: &Mark) -> (Option<u32>, u64, Option<u64>) {
    (mark.start.chapter, mark.start.byte_offset, mark.end)
}

fn copy(value: &str) -> io::Result<String> {
    let mut text = String::new();
    text.try_reserve_exact(value.len())
        .map_err(|_| OutOfMemory)?;
    text.push_str(value);
    Ok(text)
}

/// A pending notebook transaction uses the exact shared marks as its
/// commit witness. Resolve it before exchange can replace that witness.
/// Keep the writer lock until both sets and the new baseline are committed.
pub(crate) fn lock_for_exchange(root: &Path, id: BookId) -> io::Result<std::fs::File> {
    let lock = store::lock(root)?;
    let marks = Marks::load(root, id)?;
    store::load(root, id, &marks, true)?;
    Ok(lock)
}

pub struct Notebook {
    root: PathBuf,
    id: BookId,
    rows: Vec<Entry>,
}

impl Notebook {
    #[cfg(test)]
    pub(crate) fn seed(root: &Path, id: BookId, entries: &[Entry]) {
        let _lock = store::lock(root).unwrap();
        let mut marks = Marks::load(root, id).unwrap();
        store::save(root, id, entries, &mut marks).unwrap();
    }

    /// Reading a notebook never migrates or touches either record on disk.
    pub fn load(root: &Path, id: BookId) -> io::Result<Self> {
        let marks = Marks::load(root, id)?;
        let mut rows = store::load(root, id, &marks, false)?;
        reconcile(&mut rows, &marks)?;
        Ok(Self {
            root: root.to_owned(),
            id,
            rows,
        })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.rows
    }

    pub fn into_entries(self) -> Vec<Entry> {
        self.rows
    }

    /// Quick saves can overflow into local-only space. Explicit requests
    /// to add an existing row to the exchange list must fit that list.
    pub fn add(&mut self, mut entry: Entry) -> io::Result<()> {
        self.edit(move |rows| {
            let index = rows
                .binary_search_by_key(&key(&entry.mark), |e| key(&e.mark))
                .err()
                .ok_or(AlreadyExists)?;
            if rows.len() >= MAX_ENTRIES {
                return Err(StorageFull.into());
            }
            if rows.iter().filter(|e| e.shared).count() >= MAX_MARKS {
                entry.shared = false;
            }
            rows.try_reserve(1).map_err(|_| OutOfMemory)?;
            rows.insert(index, entry);
            Ok(())
        })
    }

    pub fn remove(&mut self, index: usize) -> io::Result<()> {
        self.edit(|rows| {
            if index >= rows.len() {
                return Err(InvalidInput.into());
            }
            rows.remove(index);
            Ok(())
        })
    }

    pub fn update(
        &mut self,
        index: usize,
        note: &str,
        color: Color,
        shared: bool,
    ) -> io::Result<()> {
        if note.len() > MAX_NOTE_BYTES {
            return Err(InvalidInput.into());
        }
        self.edit(|rows| {
            let row = rows.get_mut(index).ok_or(InvalidInput)?;
            row.note = copy(note)?;
            row.color = color;
            row.shared = shared;
            if rows.iter().filter(|e| e.shared).count() > MAX_MARKS {
                return Err(StorageFull.into());
            }
            Ok(())
        })
    }

    fn edit(&mut self, edit: impl FnOnce(&mut Vec<Entry>) -> io::Result<()>) -> io::Result<()> {
        let _lock = store::lock(&self.root)?;
        let mut marks = Marks::load(&self.root, self.id)?;
        let mut rows = store::load(&self.root, self.id, &marks, true)?;
        reconcile(&mut rows, &marks)?;
        if rows != self.rows {
            return Err(InvalidData.into());
        }
        edit(&mut rows)?;
        if rows != self.rows {
            store::save(&self.root, self.id, &rows, &mut marks)?;
            self.rows = rows;
        }
        Ok(())
    }
}

// A reviewed deletion removes the exchange row. Retain any rich content
// privately, so a deletion on a limited device cannot destroy a local note.
fn reconcile(rows: &mut Vec<Entry>, marks: &Marks) -> io::Result<()> {
    rows.retain_mut(|row| {
        let was_shared = row.shared;
        row.shared = marks
            .entries()
            .binary_search_by_key(&key(&row.mark), key)
            .is_ok();
        !was_shared || row.shared || row.has_private_data()
    });
    for m in marks.entries() {
        match rows.binary_search_by_key(&key(m), |e| key(&e.mark)) {
            Ok(i) => rows[i].mark.excerpt = copy(&m.excerpt)?,
            Err(i) => {
                rows.try_reserve(1).map_err(|_| OutOfMemory)?;
                rows.insert(
                    i,
                    Entry {
                        mark: Mark {
                            start: m.start,
                            end: m.end,
                            excerpt: copy(&m.excerpt)?,
                        },
                        quote: String::new(),
                        note: String::new(),
                        color: Color::default(),
                        shared: true,
                    },
                );
            }
        }
    }
    Ok(())
}
