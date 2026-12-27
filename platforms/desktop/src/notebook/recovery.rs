//! An explicit review of a single unreadable notebook. Never use a missing
//! passage as evidence of deletion here. A user can discard one passage or
//! choose either private version independently of the other choices.
//!
//! Hold two complete raw notebooks (8 MiB each), two decoded sets, up to
//! 8,288 coordinates and one 32-mark list. Recheck one file at a time.
//! Applying adds one merged set and one encoded output. No directory scan.
use super::{
    BookId, Color, Entry, Mark, Marks, Notebook, Path, PathBuf, copy, io, key, record, store,
};
use std::{
    fs::File,
    io::{ErrorKind::*, Write},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    Saved,
    Pending,
    Exchanged,
    Remove,
}

pub(crate) struct Comparison<'a> {
    pub saved: Option<&'a Entry>,
    pub pending: Option<&'a Entry>,
    pub exchanged: Option<&'a Mark>,
    pub choice: Choice,
}

impl Comparison<'_> {
    fn differs(&self) -> bool {
        self.saved != self.pending
            || self.saved.filter(|e| e.shared).map(|e| &e.mark) != self.exchanged
    }

    // Never opt a missing passage back into sharing. Conversely a current
    // exchange row keeps its short caption, with no private data attached.
    fn selected(&self) -> io::Result<Option<Entry>> {
        let local = match self.choice {
            Choice::Remove => return Ok(None),
            Choice::Saved => self.saved,
            Choice::Pending => self.pending,
            Choice::Exchanged => None,
        };
        let mark = self
            .exchanged
            .or_else(|| local.map(|e| &e.mark))
            .ok_or(InvalidInput)?;
        Ok(Some(Entry {
            mark: Mark {
                start: mark.start,
                end: mark.end,
                excerpt: copy(&mark.excerpt)?,
            },
            note: copy(local.map_or("", |e| e.note.as_str()))?,
            quote: copy(local.map_or("", |e| e.quote.as_str()))?,
            color: local.map_or(Color::default(), |e| e.color),
            shared: self.exchanged.is_some(),
        }))
    }
}

type Position = (Option<u32>, u64, Option<u64>);

struct Selection {
    position: Position,
    differs: bool,
    choice: Choice,
}

struct Versions {
    saved: Vec<Entry>,
    pending: Vec<Entry>,
    marks: Marks,
}

impl Versions {
    fn compare(&self, position: Position, choice: Choice) -> Comparison<'_> {
        let entry = |rows: &[Entry]| rows.binary_search_by_key(&position, |e| key(&e.mark)).ok();
        let marks = self.marks.entries();
        Comparison {
            saved: entry(&self.saved).map(|i| &self.saved[i]),
            pending: entry(&self.pending).map(|i| &self.pending[i]),
            exchanged: marks
                .binary_search_by_key(&position, key)
                .ok()
                .map(|i| &marks[i]),
            choice,
        }
    }

    fn choices(&self) -> io::Result<Vec<Selection>> {
        let mut positions = Vec::new();
        let marks = self.marks.entries();
        positions
            .try_reserve_exact(self.saved.len() + self.pending.len() + marks.len())
            .map_err(|_| OutOfMemory)?;
        positions.extend(self.saved.iter().chain(&self.pending).map(|e| key(&e.mark)));
        positions.extend(marks.iter().map(key));
        positions.sort_unstable();
        positions.dedup();
        let mut choices = Vec::new();
        choices
            .try_reserve_exact(positions.len())
            .map_err(|_| OutOfMemory)?;
        for position in positions {
            let row = self.compare(position, Choice::Exchanged);
            // Prefer an actual note to an empty field, then richer content.
            // In a tie the staged revision is the proposed choice.
            let richness = |e: &Entry| {
                (
                    !e.note.is_empty(),
                    !e.quote.is_empty(),
                    e.color != Color::default(),
                )
            };
            let choice = match (row.saved, row.pending) {
                (Some(a), Some(b)) if richness(a) > richness(b) => Choice::Saved,
                (_, Some(_)) => Choice::Pending,
                (Some(_), None) => Choice::Saved,
                (None, None) => Choice::Exchanged,
            };
            choices.push(Selection {
                position,
                differs: row.differs(),
                choice,
            });
        }
        choices.sort_unstable_by_key(|row| (!row.differs, row.position));
        Ok(choices)
    }
}

const MARK_BYTES: usize = 4096; // SNM1 fits in 3,769 bytes

struct Original {
    path: PathBuf,
    limit: usize,
    bytes: Option<Vec<u8>>,
}

impl Original {
    fn read(path: PathBuf, limit: usize) -> io::Result<Self> {
        let bytes = store::bytes(&path, false, limit)?;
        Ok(Self { path, limit, bytes })
    }

    fn decode(&self, id: BookId, damaged: &mut usize) -> io::Result<Vec<Entry>> {
        let Some(bytes) = &self.bytes else {
            return Ok(Vec::new());
        };
        match record::decode(id, bytes) {
            Ok((_, entries)) => Ok(entries),
            Err(e) if e.kind() == InvalidData => {
                *damaged += 1;
                Ok(Vec::new())
            }
            Err(error) => Err(error),
        }
    }
}

pub(crate) struct Recovery {
    root: PathBuf,
    id: BookId,
    originals: [Original; 4],
    versions: Versions,
    choices: Vec<Selection>,
    damaged: usize,
}

impl Recovery {
    pub fn review(root: &Path, id: BookId) -> io::Result<Option<Self>> {
        // Share the writer's lock while capturing all four snapshots.
        // Review must never create the notebook folder or a lock file.
        let dir = root.join(store::DIR);
        store::inspect(root, true, false)?;
        let exists = store::inspect(&dir, true, false)?.is_some();
        #[cfg(unix)]
        let _guard = if exists {
            let file = File::open(&dir)?;
            file.try_lock_shared()?;
            Some(file)
        } else {
            None
        };
        match Notebook::load(root, id) {
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == InvalidData => (),
            Err(error) => return Err(error),
        }
        if !exists {
            return Err(InvalidData.into());
        }
        let marks = Marks::load(root, id)?;
        let notes = dir.join(format!("{id}.notes"));
        let shared = root.join("annotations").join(format!("{id}.marks"));
        let originals = [
            Original::read(notes.clone(), record::MAX_BYTES)?,
            Original::read(notes.with_extension("pending"), record::MAX_BYTES)?,
            Original::read(shared.clone(), MARK_BYTES)?,
            Original::read(shared.with_extension("bak"), MARK_BYTES)?,
        ];
        let mut damaged = 0;
        let versions = Versions {
            saved: originals[0].decode(id, &mut damaged)?,
            pending: originals[1].decode(id, &mut damaged)?,
            marks,
        };
        let choices = versions.choices()?;
        if choices.is_empty() {
            return Err(InvalidData.into());
        }
        Ok(Some(Self {
            root: root.to_owned(),
            id,
            originals,
            versions,
            choices,
            damaged,
        }))
    }

    pub fn len(&self) -> usize {
        self.choices.len()
    }
    pub fn damaged(&self) -> usize {
        self.damaged
    }
    pub fn conflicts(&self) -> usize {
        self.choices.partition_point(|entry| entry.differs)
    }

    pub fn row(&self, index: usize) -> Option<Comparison<'_>> {
        let row = self.choices.get(index)?;
        Some(self.versions.compare(row.position, row.choice))
    }

    pub fn choose(&mut self, index: usize, choice: Choice) -> io::Result<()> {
        let row = self.row(index).ok_or(InvalidInput)?;
        let valid = match choice {
            Choice::Saved => row.saved.is_some(),
            Choice::Pending => row.pending.is_some(),
            Choice::Exchanged => row.exchanged.is_some(),
            Choice::Remove => true,
        };
        if !valid {
            return Err(InvalidInput.into());
        }
        self.choices[index].choice = choice;
        Ok(())
    }

    fn check(&self) -> io::Result<Marks> {
        let marks = Marks::load(&self.root, self.id)?;
        if marks.entries() != self.versions.marks.entries() {
            return Err(InvalidData.into());
        }
        for item in &self.originals {
            if store::bytes(&item.path, true, item.limit)? != item.bytes {
                return Err(InvalidData.into());
            }
        }
        Ok(marks)
    }

    fn archive(&self) -> io::Result<PathBuf> {
        let dir = self.root.join(store::DIR);
        let mut builder = tempfile::Builder::new();
        let prefix = format!("recovered-{}-", self.id);
        builder.prefix(&prefix);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let saved = builder.tempdir_in(&dir)?;
        for item in &self.originals {
            if let Some(data) = &item.bytes {
                let mut file = File::create_new(
                    saved
                        .path()
                        .join(item.path.file_name().ok_or(InvalidInput)?),
                )?;
                file.write_all(data)?;
                file.sync_all()?;
            }
        }
        #[cfg(unix)]
        {
            File::open(saved.path())?.sync_all()?;
            File::open(dir)?.sync_all()?;
        }
        Ok(saved.keep())
    }

    pub fn apply(&self) -> io::Result<PathBuf> {
        let mut rows = Vec::new();
        rows.try_reserve_exact(self.len())
            .map_err(|_| OutOfMemory)?;
        for i in 0..self.len() {
            if let Some(entry) = self.row(i).ok_or(InvalidInput)?.selected()? {
                rows.push(entry);
            }
        }
        rows.sort_unstable_by_key(|e| key(&e.mark));
        // Reject an oversized union before retaining any files.
        let encoded = record::encode(self.id, self.versions.marks.entries(), &rows)?;
        let _lock = store::lock(&self.root)?;
        self.check()?;
        let archive = self.archive()?;
        let mut marks = self.check()?;
        store::publish(
            &self.root,
            self.id,
            &rows,
            &mut marks,
            &encoded,
            self.originals[1].bytes.as_deref(),
        )?;
        Ok(archive)
    }
}
