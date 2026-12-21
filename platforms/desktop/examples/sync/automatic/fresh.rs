//! A first pull needs a valid local value for the protocol, but must never
//! manufacture a .position or promote a damaged/legacy/backup save.
use super::{CHANGED, LOCAL, local};
use sinopia_core::{BookId, ProgressStore, Publication, ReadingPosition};
use sinopia_kosync::{Document, Local, whole_book_fraction};
use sinopia_storage::FileProgressStore;
use std::{
    fs::File,
    io::{self, Cursor, Read},
    path::Path,
};

pub(super) enum Input {
    Saved(Box<local::Snapshot>),
    Fresh {
        book: BookId,
        bytes: Vec<u8>,
        start: Local,
    },
}

// Ask the normal reader which legacy save applies to this EPUB. Suppress
// its migration write, including the marker it creates for unrelated books.
struct Probe(FileProgressStore);

impl ProgressStore for Probe {
    type Error = io::Error;

    fn has_legacy_epub(&self) -> io::Result<bool> {
        self.0.has_legacy_epub()
    }

    fn load(&self, book: BookId) -> io::Result<Option<ReadingPosition>> {
        self.0.load(book)
    }

    fn save(&mut self, _: BookId, _: ReadingPosition) -> io::Result<()> {
        Ok(())
    }
}

fn absent(state: &Path, book: BookId) -> bool {
    ["position", "bak", "new"].iter().all(|ext| {
        state
            .join(format!("{book}.{ext}"))
            .symlink_metadata()
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    })
}

fn same_file(epub: &Path, bytes: &[u8]) -> io::Result<bool> {
    let meta = epub.symlink_metadata()?;
    if !meta.is_file() || meta.len() != bytes.len() as u64 {
        return Ok(false);
    }
    let mut file = File::open(epub)?;
    let mut buffer = [0; 8192];
    for chunk in bytes.chunks(buffer.len()) {
        file.read_exact(&mut buffer[..chunk.len()])?;
        if chunk != &buffer[..chunk.len()] {
            return Ok(false);
        }
    }
    Ok(file.read(&mut [0])? == 0)
}

impl Input {
    pub(super) fn load(epub: &Path, state: &Path, fat: bool) -> Result<Self, String> {
        match local::load(epub, state, fat, 0) {
            Ok(snapshot) => return Ok(Self::Saved(Box::new(snapshot))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(_) => return Err(LOCAL.into()),
        }
        let meta = epub.symlink_metadata().map_err(|_| LOCAL)?;
        if !meta.is_file() || meta.len() > local::MAX_EPUB_BYTES as u64 {
            return Err(LOCAL.into());
        }
        let mut file = File::open(epub).map_err(|_| LOCAL)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(meta.len() as usize)
            .map_err(|_| LOCAL)?;
        bytes.resize(meta.len() as usize, 0);
        file.read_exact(&mut bytes).map_err(|_| LOCAL)?;
        if file.read(&mut [0]).map_err(|_| LOCAL)? != 0 {
            return Err(CHANGED.into());
        }
        let publication = Publication::open(bytes.as_slice()).map_err(|_| LOCAL)?;
        let book = publication.book_id();
        if !absent(state, book)
            || publication
                .saved_position(&mut Probe(FileProgressStore::new(state)))
                .map_err(|_| LOCAL)?
                .is_some()
        {
            return Err(LOCAL.into());
        }
        let mut first = None;
        for chapter in 0..publication.spine().len() {
            if let Some(section) = publication.open_chapter(chapter).map_err(|_| LOCAL)?
                && !section.text().is_empty()
            {
                first = Some(ReadingPosition {
                    chapter: Some(chapter as u32),
                    byte_offset: 0,
                });
                break;
            }
        }
        let position = first.ok_or(LOCAL)?;
        let start = Local {
            document: Document::fingerprint(Cursor::new(&bytes)).map_err(|_| LOCAL)?,
            position,
            whole_book_fraction: whole_book_fraction(&publication, position).map_err(|_| LOCAL)?,
            modified: 0,
        };
        drop(publication);
        Ok(Self::Fresh { book, bytes, start })
    }

    pub(super) fn parts(&self) -> (BookId, &[u8], &Local) {
        match self {
            Self::Saved(s) => (s.book, &s.epub, &s.local),
            Self::Fresh { book, bytes, start } => (*book, bytes, start),
        }
    }

    pub(super) fn unchanged(&self, epub: &Path, state: &Path) -> bool {
        match self {
            Self::Saved(snapshot) => snapshot.unchanged(),
            Self::Fresh { book, bytes, .. } => {
                same_file(epub, bytes).unwrap_or(false) && absent(state, *book)
            }
        }
    }
}
