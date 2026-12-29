//! Bookmarks and highlights for a single book. One writer per state root.
//! Coordinates are in normalized chapter text. The host with the open book
//! checks chapter membership and source character boundaries when navigating.
mod list;
pub use list::{Filter, bookmark, highlight};
mod record;
mod store;
#[cfg(test)]
mod tests;

use sinopia_core::{BookId, ReadingPosition, TextReader};
use std::{
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

pub const MAX_MARKS: usize = 32;
pub const MAX_EXCERPT_BYTES: usize = 96;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Mark {
    pub start: ReadingPosition,
    /// Exclusive byte offset in the same chapter. None denotes a bookmark.
    pub end: Option<u64>,
    pub excerpt: String,
}

pub fn page_excerpt(text: &str) -> String {
    let mut s = String::new();
    if s.try_reserve_exact(MAX_EXCERPT_BYTES).is_err() {
        return s;
    }
    for c in text.chars() {
        if s.len() + c.len_utf8() > MAX_EXCERPT_BYTES {
            break;
        }
        if c.is_whitespace() || c.is_control() {
            if !s.is_empty() && !s.ends_with(' ') {
                s.push(' ');
            }
        } else {
            s.push(c);
        }
    }
    s
}
/// Convert normalized page offsets to a portable bookmark or highlight.
/// Reject stale anchors, wrong chapters and partial UTF-8 boundaries.
pub fn mark(reader: &TextReader<'_>, start: ReadingPosition, end: Option<u64>) -> Option<Mark> {
    let pos = reader.position();
    if start.chapter != pos.chapter || end.is_some_and(|end| end <= start.byte_offset) {
        return None;
    }
    let page = reader.page_text();
    let a = usize::try_from(start.byte_offset.checked_sub(pos.byte_offset)?).ok()?;
    let b = if let Some(end) = end {
        usize::try_from(end.checked_sub(pos.byte_offset)?).ok()?
    } else {
        page.len()
    };
    Some(Mark {
        start,
        end,
        excerpt: page_excerpt(page.get(a..b)?),
    })
}

impl Mark {
    fn key(&self) -> (Option<u32>, u64, Option<u64>) {
        (self.start.chapter, self.start.byte_offset, self.end)
    }

    fn valid(&self) -> bool {
        self.start.chapter != Some(u32::MAX)
            && self.start.byte_offset != u64::MAX
            && self
                .end
                .is_none_or(|end| end > self.start.byte_offset && end != u64::MAX)
            && self.excerpt.len() <= MAX_EXCERPT_BYTES
            && !self.excerpt.contains('\0')
    }
}

pub struct Marks {
    root: PathBuf,
    id: BookId,
    entries: Vec<Mark>,
}

impl Marks {
    /// Read without creating any files. Interrupted rotation can leave a
    /// backup as the sole committed record. Corrupt records are errors.
    pub fn load(root: &Path, id: BookId) -> io::Result<Self> {
        Ok(Self {
            root: root.to_owned(),
            id,
            entries: store::load(root, id)?,
        })
    }

    /// Sorted by chapter, then starting byte, then ending byte. Bookmarks
    /// precede highlights starting at the same position.
    pub fn entries(&self) -> &[Mark] {
        &self.entries
    }

    /// Save before exposing the edit. The same range cannot be added twice,
    /// even with a different excerpt. Excerpts are never silently truncated.
    pub fn add(&mut self, mut mark: Mark) -> io::Result<()> {
        if !mark.valid() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let index = match self.entries.binary_search_by_key(&mark.key(), Mark::key) {
            Ok(_) => return Err(ErrorKind::AlreadyExists.into()),
            Err(i) => i,
        };
        if self.entries.len() == MAX_MARKS {
            return Err(ErrorKind::StorageFull.into());
        }
        // Do not retain a whole chapter's allocation for a short excerpt.
        if mark.excerpt.capacity() > MAX_EXCERPT_BYTES {
            mark.excerpt = excerpt(&mark.excerpt)?;
        }
        self.entries
            .try_reserve_exact(1)
            .map_err(|_| ErrorKind::OutOfMemory)?;
        let (left, right) = self.entries.split_at(index);
        store::commit(self, left.iter().chain([&mark]).chain(right))?;
        self.entries.insert(index, mark);
        Ok(())
    }

    /// Count new ranges without touching either filesystem. The excerpt is
    /// a display hint and may differ between hosts at the same anchor.
    pub fn additions_from(&self, source: &Self) -> io::Result<usize> {
        if self.id != source.id {
            return Err(ErrorKind::InvalidInput.into());
        }
        let count = source
            .entries
            .iter()
            .filter(|m| {
                self.entries
                    .binary_search_by_key(&m.key(), Mark::key)
                    .is_err()
            })
            .count();
        if self.entries.len() + count > MAX_MARKS {
            return Err(ErrorKind::StorageFull.into());
        }
        Ok(count)
    }

    /// Copy missing passages from a reviewed snapshot in one rotation.
    /// Keep local captions and never interpret absence as a deletion.
    pub fn import_from(&mut self, source: &Self) -> io::Result<usize> {
        let count = self.additions_from(source)?;
        if count == 0 {
            return Ok(0);
        }
        let missing = source.entries.iter().filter(|m| {
            self.entries
                .binary_search_by_key(&m.key(), Mark::key)
                .is_err()
        });
        let merged = Self::collect(self.entries.iter().chain(missing))?;
        self.publish(merged)?;
        Ok(count)
    }

    /// Replace a reviewed snapshot in a single checked rotation. The caller
    /// decides which ranges to retain. Reject excess or duplicate entries
    /// before touching the old record, including for an empty replacement.
    pub fn replace_with<'a>(
        &mut self,
        marks: impl IntoIterator<Item = &'a Mark>,
    ) -> io::Result<()> {
        self.publish(Self::collect(marks.into_iter())?)
    }

    fn collect<'a>(marks: impl Iterator<Item = &'a Mark>) -> io::Result<Vec<Mark>> {
        let mut merged = Vec::new();
        merged
            .try_reserve_exact(marks.size_hint().0.min(MAX_MARKS))
            .map_err(|_| ErrorKind::OutOfMemory)?;
        for m in marks {
            if merged.len() == MAX_MARKS {
                return Err(ErrorKind::StorageFull.into());
            }
            if !m.valid() {
                return Err(ErrorKind::InvalidInput.into());
            }
            merged.try_reserve(1).map_err(|_| ErrorKind::OutOfMemory)?;
            merged.push(Mark {
                start: m.start,
                end: m.end,
                excerpt: excerpt(&m.excerpt)?,
            });
        }
        merged.sort_unstable_by_key(Mark::key);
        if merged.windows(2).any(|w| w[0].key() == w[1].key()) {
            return Err(ErrorKind::AlreadyExists.into());
        }
        Ok(merged)
    }

    fn publish(&mut self, merged: Vec<Mark>) -> io::Result<()> {
        if self.entries != merged {
            store::commit(self, merged.iter())?;
            self.entries = merged;
        }
        Ok(())
    }

    /// Removing the last entry commits an empty list, so a backup cannot
    /// bring a deliberately removed mark back on the next boot.
    pub fn remove(&mut self, index: usize) -> io::Result<()> {
        if index >= self.entries.len() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let (left, right) = self.entries.split_at(index);
        store::commit(self, left.iter().chain(&right[1..]))?;
        self.entries.remove(index);
        Ok(())
    }
}

fn excerpt(text: &str) -> io::Result<String> {
    let mut value = String::new();
    value
        .try_reserve_exact(text.len())
        .map_err(|_| ErrorKind::OutOfMemory)?;
    value.push_str(text);
    Ok(value)
}
