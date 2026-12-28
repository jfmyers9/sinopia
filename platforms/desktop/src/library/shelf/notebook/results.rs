//! One immutable search result. Keep only offsets, book metadata and a
//! small display window in memory. Export reads exactly the rows seen by
//! the user even if another process edits or removes a source notebook.
use super::{Entry, excerpt, location, normalized};
use sinopia_core::BookId;
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Write},
    path::PathBuf,
    sync::Arc,
};

pub(super) type Result<T> = std::result::Result<T, &'static str>;
pub(super) const MEMORY: &str = "Not enough memory for notebook";
const DISK: &str = "Cannot store matches · Check temporary disk space";
const MAX_MATCHES: usize = 1 << 20;
const MAX_BYTES: u32 = 512 << 20;
pub(super) const MAX_VISIBLE: usize = 24;

pub(super) struct Volume {
    pub id: BookId,
    pub title: String,
    pub path: Option<PathBuf>,
    first: usize,
    offsets: Vec<u32>,
}

impl Volume {
    pub fn new(id: BookId, title: String, path: Option<PathBuf>) -> Self {
        Self {
            id,
            title,
            path,
            first: 0,
            offsets: Vec::new(),
        }
    }
}

#[derive(Default)]
struct Index {
    file: Option<File>,
    books: Vec<Volume>,
}

#[derive(Default)]
pub(super) struct Snapshot {
    index: Arc<Index>,
    pub len: usize,
    pub skipped: usize,
    pub previews: usize,
    first: usize,
    cache: Vec<(usize, Entry)>,
}

#[derive(Default)]
pub(super) struct Builder {
    books: Vec<Volume>,
    file: Option<BufWriter<File>>,
    bytes: u32,
    pub data: Snapshot,
}

fn private_results() -> io::Result<File> {
    let file = tempfile::tempfile()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // Some platforms emulate anonymous files with an immediate
        // unlink. Check it actually succeeded before writing private notes.
        if file.metadata()?.nlink() != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

impl Builder {
    pub fn include(
        &mut self,
        mut book: Volume,
        entries: Vec<Entry>,
        query: &str,
        cancelled: &impl Fn() -> bool,
    ) -> Result<()> {
        let all = query.is_empty() || normalized(&book.title).contains(query);
        for entry in entries {
            if cancelled() {
                return Err("Search cancelled");
            }
            if !all
                && ![
                    excerpt(&entry),
                    &entry.note,
                    entry.color.label(),
                    &location(&entry),
                ]
                .iter()
                .any(|s| normalized(s).contains(query))
            {
                continue;
            }
            if self.data.len == MAX_MATCHES {
                return Err("Over 1,048,576 matches · Narrow your search");
            }
            let encoded = entry.encode_match(book.id).map_err(|_| MEMORY)?;
            let end = self.bytes + encoded.len() as u32;
            if end > MAX_BYTES {
                return Err("Matches exceed 512 MiB · Narrow your search");
            }
            if self.file.is_none() {
                self.file = Some(BufWriter::new(private_results().map_err(|_| DISK)?));
            }
            self.file
                .as_mut()
                .unwrap()
                .write_all(&encoded)
                .map_err(|_| DISK)?;
            book.offsets.try_reserve(2).map_err(|_| MEMORY)?;
            if book.offsets.is_empty() {
                book.offsets.push(self.bytes);
            }
            book.offsets.push(end);
            self.bytes = end;
            self.data.len += 1;
        }
        if !book.offsets.is_empty() {
            self.books.try_reserve(1).map_err(|_| MEMORY)?;
            self.books.push(book);
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<Snapshot> {
        let file = self
            .file
            .map(BufWriter::into_inner)
            .transpose()
            .map_err(|_| DISK)?;
        self.books.sort_unstable_by(|a, b| {
            a.path
                .is_none()
                .cmp(&b.path.is_none())
                .then(a.title.cmp(&b.title))
                .then(a.id.cmp(&b.id))
        });
        let mut first = 0;
        for book in &mut self.books {
            book.first = first;
            first += book.offsets.len() - 1;
        }
        self.data.index = Arc::new(Index {
            file,
            books: self.books,
        });
        self.data.focus(0)?;
        Ok(self.data)
    }
}

// The notebook and its export must never seek a shared file cursor.
// Read each contiguous span with an independent positional cursor on Mac.
#[cfg(unix)]
fn reader(file: &File, at: u64) -> io::Result<impl Read + '_> {
    struct At<'a>(&'a File, u64);
    impl Read for At<'_> {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            use std::os::unix::fs::FileExt;
            let n = self.0.read_at(output, self.1)?;
            self.1 += n as u64;
            Ok(n)
        }
    }
    Ok(At(file, at))
}

#[cfg(not(unix))]
fn reader(mut file: &File, at: u64) -> io::Result<impl Read + '_> {
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(at))?;
    Ok(file)
}

impl Index {
    fn visit(
        &self,
        from: usize,
        to: usize,
        mut visit: impl FnMut(usize, &Volume, Entry) -> io::Result<()>,
    ) -> io::Result<()> {
        if from >= to {
            return Ok(());
        }
        let file = self.file.as_ref().ok_or(io::ErrorKind::NotFound)?;
        let mut bytes = Vec::new();
        let start = self
            .books
            .partition_point(|v| v.first <= from)
            .saturating_sub(1);
        for (index, book) in self
            .books
            .iter()
            .enumerate()
            .skip(start)
            .take_while(|(_, b)| b.first < to)
        {
            let begin = from.saturating_sub(book.first);
            let end = (to - book.first).min(book.offsets.len() - 1);
            let mut file = BufReader::new(reader(file, u64::from(book.offsets[begin]))?);
            for offsets in book.offsets[begin..=end].windows(2) {
                let len = (offsets[1] - offsets[0]) as usize;
                bytes.clear();
                bytes
                    .try_reserve_exact(len)
                    .map_err(|_| io::ErrorKind::OutOfMemory)?;
                bytes.resize(len, 0);
                file.read_exact(&mut bytes)?;
                visit(index, book, Entry::decode_match(book.id, &bytes)?)?;
            }
        }
        Ok(())
    }
}

impl Snapshot {
    // Cover every possible list alignment up to MAX_VISIBLE rows. Painting
    // itself never reads from disk, even when resizing the window.
    pub fn focus(&mut self, index: usize) -> Result<()> {
        let block = index / MAX_VISIBLE * MAX_VISIBLE;
        let from = block.saturating_sub(MAX_VISIBLE);
        let to = (block + 2 * MAX_VISIBLE).min(self.len);
        if from >= self.first && to <= self.first + self.cache.len() {
            return Ok(());
        }
        let mut cache = std::mem::take(&mut self.cache);
        cache.clear();
        cache.try_reserve_exact(to - from).map_err(|_| MEMORY)?;
        self.index
            .visit(from, to, |i, _, entry| {
                cache.push((i, entry));
                Ok(())
            })
            .map_err(|_| "Cannot read matches · Reopen notebook")?;
        self.cache = cache;
        self.first = from;
        Ok(())
    }

    pub fn row(&self, index: usize) -> Option<(&Volume, &Entry)> {
        let (i, entry) = self.cache.get(index.checked_sub(self.first)?)?;
        Some((&self.index.books[*i], entry))
    }

    #[cfg(any(target_os = "macos", test))]
    pub fn rows(&self) -> Rows {
        Rows {
            index: self.index.clone(),
            len: self.len,
        }
    }
}

#[cfg(any(target_os = "macos", test))]
pub(super) struct Rows {
    index: Arc<Index>,
    len: usize,
}

#[cfg(any(target_os = "macos", test))]
impl Rows {
    pub fn write(
        &self,
        file: &mut File,
        progress: impl Fn(usize) -> io::Result<()>,
    ) -> io::Result<usize> {
        let mut done = 0;
        progress(0)?;
        let mut out = BufWriter::with_capacity(64 << 10, file);
        writeln!(out, "# Sinopia Notebook\n")?;
        self.index.visit(0, self.len, |_, book, entry| {
            crate::notebook_export::write_entry(&mut out, &book.title, book.id, &entry)?;
            done += 1;
            progress(done)
        })?;
        out.flush()?;
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notebook::Color;
    use sinopia_core::ReadingPosition;
    use sinopia_device::annotations::Mark;

    #[test]
    fn only_matches_consume_the_budget_and_exhaustion_advises_a_narrower_query() {
        let id = BookId::for_text("A");
        let book = || Volume::new(id, "A".into(), None);
        let entries = || {
            vec![Entry {
                mark: Mark {
                    start: ReadingPosition {
                        chapter: None,
                        byte_offset: 0,
                    },
                    end: None,
                    excerpt: "bookmark".into(),
                },
                quote: String::new(),
                note: "violet".into(),
                color: Color::Blue,
                shared: false,
            }]
        };
        let mut builder = Builder {
            bytes: MAX_BYTES,
            ..Default::default()
        };
        builder
            .include(book(), entries(), "red", &|| false)
            .unwrap();
        assert_eq!(
            builder.include(book(), entries(), "violet", &|| false),
            Err("Matches exceed 512 MiB · Narrow your search")
        );
        assert!(builder.file.is_none());
        builder.data.len = MAX_MATCHES;
        assert_eq!(
            builder.include(book(), entries(), "", &|| false),
            Err("Over 1,048,576 matches · Narrow your search")
        );
    }
}
