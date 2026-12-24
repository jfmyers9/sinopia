//! Read-only input for a single sync review. The host must keep the reader
//! closed through confirmation and any write. A recheck is not a file lock.
use sinopia_core::{BookId, Publication, ReadingPosition};
use sinopia_kosync::{
    Document, Local, Passages, ProgressError, verified_passages_at, whole_book_fraction,
};
use sinopia_storage::record;
use std::{
    fs::File,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};

#[path = "local/manual.rs"]
mod manual;
pub use manual::Manual;

/// Match the desktop OPDS import ceiling.
pub const MAX_EPUB_BYTES: usize = 64 * 1024 * 1024;
const MAX_SAVE_BYTES: usize = 33; // 2:<u32>:<u64>

// Automatic sessions retain their existing byte snapshots. Interactive
// reviews keep an open, seekable file for the duration of the transaction.
pub struct Snapshot<E = Vec<u8>> {
    pub epub: E,
    pub book: BookId,
    pub local: Local,
    source: Source,
    save: Source,
    save_bytes: Vec<u8>,
    map: Option<MapFile>,
    fat: bool,
}

struct MapFile {
    selected: PathBuf,
    source: Source,
    bytes: Vec<u8>,
}

// Compare metadata as well as bytes to notice a replacement with identical
// contents where the filesystem exposes it. Access time changes on our reads.
#[derive(PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
    #[cfg(not(unix))]
    created: Option<SystemTime>,
}

impl Stamp {
    fn read(path: &Path) -> io::Result<Self> {
        Self::from_metadata(path.symlink_metadata()?)
    }

    fn from_metadata(meta: std::fs::Metadata) -> io::Result<Self> {
        if !meta.is_file() {
            return Err(invalid("Expected a regular sync input file"));
        }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
            #[cfg(not(unix))]
            created: meta.created().ok(),
        })
    }
}

struct Source {
    path: PathBuf,
    stamp: Stamp,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

impl Source {
    fn read(path: &Path, limit: usize) -> io::Result<(Self, Vec<u8>)> {
        let stamp = Stamp::read(path)?;
        if stamp.len > limit as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Sync input exceeds the {limit}-byte limit"),
            ));
        }
        let mut file = File::open(path)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(stamp.len as usize)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        bytes.resize(stamp.len as usize, 0);
        file.read_exact(&mut bytes)?;
        if file.read(&mut [0])? != 0 || Stamp::read(path)? != stamp {
            return Err(invalid("Sync input changed while reading"));
        }
        Ok((
            Self {
                path: path.to_owned(),
                stamp,
            },
            bytes,
        ))
    }

    fn matches(&self, bytes: &[u8]) -> io::Result<bool> {
        if bytes.len() as u64 != self.stamp.len || Stamp::read(&self.path)? != self.stamp {
            return Ok(false);
        }
        let mut file = File::open(&self.path)?;
        let mut buffer = [0; 8192];
        for chunk in bytes.chunks(buffer.len()) {
            file.read_exact(&mut buffer[..chunk.len()])?;
            if chunk != &buffer[..chunk.len()] {
                return Ok(false);
            }
        }
        Ok(file.read(&mut [0])? == 0 && Stamp::read(&self.path)? == self.stamp)
    }
}

// FAT save truncates .new and rotates .bak. Reject linked sidecars before
// handing control back to the host, even if the primary is readable.
fn check_rotation(save: &Path, protected: &Path) -> io::Result<()> {
    for ext in ["new", "bak"] {
        let path = save.with_extension(ext);
        let meta = match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        if !meta.is_file() || path.canonicalize()? == protected.canonicalize()? {
            return Err(invalid("Unsafe FAT progress sidecar"));
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&meta) > 1 {
            return Err(invalid("Linked FAT progress sidecar"));
        }
    }
    Ok(())
}

/// Capture one existing, canonical v2 EPUB save. In FAT mode require a
/// committed .position too. Never migrate, repair or promote a backup here.
/// The caller supplies the reading event time in Unix seconds (0 if unknown).
pub fn load(epub: &Path, state: &Path, fat: bool, modified: u64) -> io::Result<Snapshot> {
    let (source, epub) = Source::read(epub, MAX_EPUB_BYTES)?;
    let publication = Publication::open(epub.as_slice()).map_err(|_| invalid("Invalid EPUB"))?;
    let book = publication.book_id();
    let (save, bytes, position) = saved(state, book, fat, &source.path)?;
    let fraction = whole_book_fraction(&publication, position).map_err(|error| match error {
        ProgressError::InvalidPosition => invalid("Invalid saved EPUB anchor"),
        ProgressError::EmptyBook => invalid("EPUB contains no readable text"),
        ProgressError::Publication(_) => invalid("Could not read all EPUB chapters"),
    })?;
    drop(publication);
    let local = Local {
        document: Document::fingerprint(Cursor::new(&epub))?,
        position,
        whole_book_fraction: fraction,
        modified,
    };
    Ok(Snapshot {
        epub,
        book,
        local,
        source,
        save,
        save_bytes: bytes,
        map: None,
        fat,
    })
}

fn saved(
    state: &Path,
    book: BookId,
    fat: bool,
    epub: &Path,
) -> io::Result<(Source, Vec<u8>, ReadingPosition)> {
    let path = state.join(format!("{book}.position"));
    let (save, bytes) = Source::read(&path, MAX_SAVE_BYTES)?;
    if fat {
        check_rotation(&path, epub)?;
    }
    let position = std::str::from_utf8(&bytes)
        .ok()
        .and_then(record::decode)
        .filter(|p| p.chapter.is_some() && record::encode(*p).as_bytes() == bytes)
        .ok_or_else(|| invalid("Expected a canonical EPUB position"))?;
    Ok((save, bytes, position))
}

impl Snapshot {
    pub fn unchanged(&self) -> bool {
        self.source.matches(&self.epub).unwrap_or(false)
            && (!self.fat || check_rotation(&self.save.path, &self.source.path).is_ok())
            && self.save.matches(&self.save_bytes).unwrap_or(false)
    }
}

impl Manual {
    // Pin the exact attestation while the menu is open and through the
    // confirmation GET. Never import a synthetic TSV as verified evidence.
    pub fn passages(&mut self, path: Option<&Path>) -> Result<Passages, String> {
        let Some(path) = path else {
            return Ok(Passages {
                document: self.local.document.clone(),
                entries: Vec::new(),
            });
        };
        // The CLI permits a link to a map. Pin its target, and never let
        // rotation truncate a selected map named like a FAT sidecar.
        let target = path
            .canonicalize()
            .map_err(|_| "Cannot open the passage map.")?;
        if self.fat {
            check_rotation(&self.save.path, &target).map_err(|_| "Unsafe passage map path.")?;
        }
        let (source, bytes) = Source::read(&target, 64 * 1024)
            .map_err(|_| "Expected a readable passage map file up to 64 KiB.")?;
        let result = verified_passages_at(bytes.as_slice(), &self.epub, self.limits(), || {
            self.epub.cancelled()
        })
        .map_err(|e| format!("Invalid passage map ({e})."))?;
        self.map = Some(MapFile {
            selected: path.to_owned(),
            source,
            bytes,
        });
        Ok(result)
    }

    fn inputs_unchanged(&self) -> bool {
        self.epub.matches(&self.source).unwrap_or(false)
            && self.map.as_ref().is_none_or(|map| {
                map.selected
                    .canonicalize()
                    .is_ok_and(|path| path == map.source.path)
                    && map.source.matches(&map.bytes).unwrap_or(false)
                    && (!self.fat || check_rotation(&self.save.path, &map.source.path).is_ok())
            })
            && (!self.fat || check_rotation(&self.save.path, &self.source.path).is_ok())
    }

    pub fn unchanged(&self) -> bool {
        self.inputs_unchanged() && self.save.matches(&self.save_bytes).unwrap_or(false)
    }

    /// Pin the newly committed record before offering undo. Keep the original
    /// EPUB snapshot, including its file identity, through the second prompt.
    pub fn pin_restored(&mut self, target: ReadingPosition) -> io::Result<()> {
        let (save, bytes) = Source::read(&self.save.path, MAX_SAVE_BYTES)?;
        if bytes != record::encode(target).as_bytes() {
            return Err(invalid("Unexpected restored position"));
        }
        self.save = save;
        self.save_bytes = bytes;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::{ProgressStore, ReadingPosition};
    use sinopia_storage::FileProgressStore;
    use std::fs;

    const EPUB: &[u8] = include_bytes!("../../tests/fixtures/the-tide-clock.epub");
    const INITIAL: ReadingPosition = ReadingPosition {
        chapter: Some(1),
        byte_offset: 439,
    };
    const RESTORED: ReadingPosition = ReadingPosition {
        chapter: Some(0),
        byte_offset: 54,
    };

    fn fixture(root: &Path, fat: bool) -> (PathBuf, PathBuf, FileProgressStore) {
        let epub = root.join("clock.epub");
        fs::write(&epub, EPUB).unwrap();
        let id = Publication::open(EPUB).unwrap().book_id();
        let mut store = if fat {
            FileProgressStore::on_fat(root)
        } else {
            FileProgressStore::new(root)
        };
        store.save(id, INITIAL).unwrap();
        (epub, root.join(format!("{id}.position")), store)
    }

    #[test]
    fn snapshot_is_read_only_and_an_intervening_turn_invalidates_undo() {
        for fat in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            let (epub, save, mut store) = fixture(root, fat);
            let shelf = root.join("recent.ids");
            fs::write(&shelf, b"shelf metadata").unwrap();
            let snapshot = load(&epub, root, fat, 0).unwrap();
            assert_eq!(snapshot.epub, EPUB);
            assert_eq!(snapshot.book.to_string(), "9ad7e5a436520384");
            assert_eq!(
                snapshot.local.document,
                Document::fingerprint(Cursor::new(EPUB)).unwrap()
            );
            assert_eq!(snapshot.local.position, INITIAL);
            assert_eq!(snapshot.local.whole_book_fraction, 1055.0 / 1880.0);
            assert_eq!(snapshot.local.modified, 0);
            assert!(snapshot.unchanged());
            assert_eq!(fs::read(&save).unwrap(), b"2:1:439");
            assert_eq!(fs::read_dir(root).unwrap().count(), 3);

            store.save(snapshot.book, RESTORED).unwrap();
            assert!(!snapshot.unchanged());
            let restored = load(&epub, root, fat, 1234).unwrap();
            assert_eq!(restored.local.modified, 1234);
            assert_eq!(restored.local.whole_book_fraction, 54.0 / 1880.0);
            assert_eq!(restored.local.position, RESTORED);
            assert!(restored.unchanged());
            assert_eq!(save.with_extension("bak").exists(), fat);
            store
                .save(
                    snapshot.book,
                    ReadingPosition {
                        byte_offset: 55,
                        ..RESTORED
                    },
                )
                .unwrap();
            assert!(!restored.unchanged());
            assert_eq!(fs::read(shelf).unwrap(), b"shelf metadata");
            assert_eq!(fs::read(&epub).unwrap(), EPUB);
            assert_eq!(fs::read_dir(root).unwrap().count(), 3 + usize::from(fat));
        }
    }

    #[test]
    fn exact_comparison_catches_same_length_change_outside_the_document_sample() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (epub, save, _) = fixture(root, false);
        // Use a legal ZIP comment to vary bytes outside the book identity
        // and sampled regions, past the first comparison buffer.
        let mut bytes = EPUB.to_vec();
        bytes.truncate(EPUB.len() - 2);
        bytes.extend_from_slice(&12_000u16.to_le_bytes());
        bytes.resize(EPUB.len() + 12_000, b'a');
        fs::write(&epub, &bytes).unwrap();
        let mut snapshot = load(&epub, root, false, 0).unwrap();
        // Measure only revalidation, excluding the retained bytes, stack
        // scratch buffer and filesystem cache.
        let measured = allocation_counter::measure(|| assert!(snapshot.unchanged()));
        println!(
            "Peak additional Rust heap during recheck: {} bytes",
            measured.bytes_max
        );
        assert!(measured.bytes_max < bytes.len() as u64);
        *bytes.last_mut().unwrap() = b'b';
        fs::write(&epub, bytes).unwrap();
        let mut replacement = load(&epub, root, false, 0).unwrap();
        assert_eq!(snapshot.book, replacement.book);
        assert_eq!(snapshot.local, replacement.local);
        assert!(!snapshot.unchanged());
        // Also exercise the byte checks with indistinguishable metadata,
        // as can happen on filesystems with coarse modification times.
        snapshot.source.stamp = Stamp::read(&epub).unwrap();
        assert!(!snapshot.unchanged());
        fs::write(&save, b"2:1:440").unwrap();
        replacement.save.stamp = Stamp::read(&save).unwrap();
        assert!(!replacement.unchanged());
        fs::remove_file(epub).unwrap();
        assert!(!snapshot.unchanged());
    }

    #[test]
    fn manual_checks_full_content_and_rechecks_before_saving() {
        use sinopia::networking::Cancellation;
        use sinopia_core::ReadAt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (path, save, _) = fixture(root, true);
        let mut bytes = EPUB[..EPUB.len() - 2].to_vec();
        bytes.extend_from_slice(&12_000u16.to_le_bytes());
        bytes.resize(EPUB.len() + 12_000, b'a');
        fs::write(&path, &bytes).unwrap();
        let cancel = Cancellation::default();
        let mut snapshot = Manual::open(&path, root, true, 0, cancel.clone()).unwrap();
        assert!(snapshot.unchanged());
        assert!(snapshot.epub.read_exact_at(0, &mut [0; 513]).is_err());
        *bytes.last_mut().unwrap() = b'b';
        fs::write(&path, bytes).unwrap();
        let current = Manual::open(&path, root, true, 0, cancel.clone()).unwrap();
        assert_eq!(current.local, snapshot.local);
        assert_eq!(current.book, snapshot.book);
        // Simulate coarse filesystem timestamps. The same-length edit was
        // outside both the text and every KOReader fingerprint sample.
        snapshot.source.stamp = Stamp::read(&path).unwrap();
        assert!(!snapshot.unchanged());
        assert!(snapshot.progress().save(snapshot.book, RESTORED).is_err());

        assert!(current.unchanged());
        cancel.cancel();
        assert!(!current.unchanged());
        assert!(current.epub.read_exact_at(0, &mut [0; 1]).is_err());
        assert!(current.progress().save(current.book, RESTORED).is_err());
        assert!(Manual::open(&path, root, true, 0, cancel).is_err());
        assert_eq!(fs::read(&save).unwrap(), b"2:1:439");
        assert!(!save.with_extension("bak").exists());
        assert!(!save.with_extension("new").exists());
    }

    #[test]
    fn missing_damaged_legacy_or_noncanonical_saves_are_never_migrated() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (epub, save, _) = fixture(root, true);
        let before = load(&epub, root, true, 0).unwrap();
        let backup = save.with_extension("bak");
        fs::rename(&save, &backup).unwrap();
        assert!(!before.unchanged());
        for fat in [false, true] {
            assert!(load(&epub, root, fat, 0).is_err());
        }
        assert!(!save.exists());
        for raw in [
            b"".as_slice(),
            b"\xff",
            b"1:-:0",
            b"1:1:439",
            b"2:01:439",
            b"2:1:+439",
            b"2:1:439\n",
            b"2:0:642",
            b"2:1:17",
            b"2:3:0",
            b"2:4294967295:18446744073709551615",
            b"2:0:18446744073709551615",
            &[b'0'; 34],
        ] {
            fs::write(&save, raw).unwrap();
            for fat in [false, true] {
                assert!(load(&epub, root, fat, 0).is_err(), "{raw:?}");
            }
            assert_eq!(fs::read(&save).unwrap(), raw);
        }
        assert_eq!(fs::read(backup).unwrap(), b"2:1:439");
        assert_eq!(fs::read_dir(root).unwrap().count(), 3);
    }

    #[test]
    fn rejects_oversize_and_unreadable_epubs_without_writes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (epub, save, _) = fixture(root, false);
        File::create(&epub)
            .unwrap()
            .set_len(MAX_EPUB_BYTES as u64 + 1)
            .unwrap();
        assert!(
            matches!(load(&epub, root, false, 0), Err(e) if e.kind() == io::ErrorKind::InvalidData)
        );
        fs::write(&epub, b"not an EPUB").unwrap();
        assert!(load(&epub, root, false, 0).is_err());
        let mut damaged = EPUB.to_vec();
        let i = damaged
            .windows(6)
            .position(|part| part == b"<body>")
            .unwrap();
        damaged[i] ^= 1;
        assert!(Publication::open(damaged.as_slice()).is_ok());
        fs::write(&epub, damaged).unwrap();
        assert!(load(&epub, root, false, 0).is_err());
        assert_eq!(fs::read(&save).unwrap(), b"2:1:439");
        assert!(load(root, root, false, 0).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn replacements_and_linked_fat_sidecars_stop_a_review() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (epub, save, _) = fixture(root, true);
        for input in [&epub, &save] {
            let snapshot = load(&epub, root, true, 0).unwrap();
            let prior = root.join("prior");
            fs::rename(input, &prior).unwrap();
            symlink(&prior, input).unwrap();
            assert!(!snapshot.unchanged());
            assert!(load(&epub, root, true, 0).is_err());
            fs::remove_file(input).unwrap();
            fs::copy(&prior, input).unwrap();
            assert!(!snapshot.unchanged());
            fs::remove_file(prior).unwrap();
        }
        for sidecar in [save.with_extension("new"), save.with_extension("bak")] {
            let snapshot = load(&epub, root, true, 0).unwrap();
            symlink(&epub, &sidecar).unwrap();
            assert!(!snapshot.unchanged());
            assert!(load(&epub, root, true, 0).is_err());
            assert!(load(&epub, root, false, 0).unwrap().unchanged());
            fs::remove_file(sidecar).unwrap();
        }
    }
}
