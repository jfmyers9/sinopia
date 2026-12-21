//! User state lives outside the disposable folder scan and the bounded
//! recents list. Filename changes never change a mark's key.
use super::state::{save_records, stamp};
use crate::{DEFAULT_FONT, Result};
use sinopia_core::{BookId, Frame, TextReader, TextStyle};
use sinopia_storage::library::{Availability, Book};
use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
pub enum Mark {
    Favourite,
    Finished,
}

impl Mark {
    fn filename(self) -> &'static str {
        match self {
            Self::Favourite => "library-favourites-v1",
            Self::Finished => "library-finished-v1",
        }
    }
}

// Each key is a BookId in its normal display format. An optional stamp
// lets an unopened text file match without laying out all text on scan.
#[derive(Default)]
pub struct Marks {
    records: BTreeMap<String, String>,
    hints: HashMap<String, String>,
}

impl Marks {
    pub fn load(dir: &Path, mark: Mark) -> io::Result<Self> {
        let data = match fs::read_to_string(dir.join(mark.filename())) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let mut result = Self::default();
        for line in data.lines() {
            let (key, hint) = line.split_once(' ').unwrap_or((line, ""));
            if key.len() != 16
                || !key.bytes().all(|b| b.is_ascii_hexdigit())
                || hint.len() > 100
                || !hint.bytes().all(|b| b.is_ascii_digit() || b == b'-')
            {
                return Err(io::Error::other("invalid library mark"));
            }
            result.records.insert(key.into(), hint.into());
        }
        result.index_hints();
        Ok(result)
    }

    fn index_hints(&mut self) {
        self.hints = self
            .records
            .iter()
            .filter(|(_, hint)| !hint.is_empty())
            .map(|(id, hint)| (hint.clone(), id.clone()))
            .collect();
    }

    pub fn has_text(&self) -> bool {
        !self.hints.is_empty()
    }

    pub fn key(&self, id: Option<BookId>, hint: Option<&str>) -> Option<&str> {
        match id {
            Some(id) => self
                .records
                .get_key_value(&id.to_string())
                .map(|(key, _)| key.as_str()),
            None => self.hints.get(hint?).map(String::as_str),
        }
    }

    /// Publish the new set only after a successful rename. Re-read before
    /// writing so a transient load failure cannot erase other marks.
    pub fn toggle(
        &mut self,
        dir: &Path,
        mark: Mark,
        id: BookId,
        hint: Option<&str>,
    ) -> io::Result<()> {
        let mut next = Self::load(dir, mark)?;
        let key = id.to_string();
        if next.records.remove(&key).is_none() {
            next.records.insert(key, hint.unwrap_or_default().into());
        }
        save_records(dir, mark.filename(), &next.records)?;
        next.index_hints();
        *self = next;
        Ok(())
    }
}

/// Marking an unopened text file asks the reader for the actual content key.
/// No ReadingView, statistics event, progress save or typography change.
pub fn identity(book: &Book<PathBuf>, frame: &Frame) -> Result<(BookId, Option<String>)> {
    let path = &book.locations[0];
    let text = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"));
    if let Some(id) = book.id {
        return Ok((id, text.then(|| stamp(path)).flatten()));
    }
    if book.availability != Availability::Unchecked || !fs::symlink_metadata(path)?.is_file() {
        return Err("book identity unavailable".into());
    }
    let source = fs::read_to_string(path)?;
    let reader = TextReader::new(source, DEFAULT_FONT, frame, TextStyle::new(24))?;
    Ok((
        reader.book_id(),
        Some(stamp(path).ok_or("missing text metadata")?),
    ))
}
