//! Per-publication library state, independent of progress and settings.
//!
//! One writer per state root. Each committed record is exactly 31 ASCII
//! bytes: "1 <book> <favourite><finished> <checksum>\n". A clear operation
//! commits 00 so recovery cannot mistake an intentional clear for a missing
//! primary. Only .txt and .bak are committed. Staging never supplies marks.
use crate::fat;
use sinopia_core::BookId;
use std::{
    fs,
    io::{self, Read},
    path::Path,
};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marks {
    pub favourite: bool,
    pub finished: bool,
}

impl Marks {
    pub fn favourite_action(self) -> &'static str {
        if self.favourite {
            "Remove favourite"
        } else {
            "Add favourite"
        }
    }
    pub fn finished_action(self) -> &'static str {
        if self.finished {
            "Mark unfinished"
        } else {
            "Mark finished"
        }
    }
    pub fn open_action(self, resumable: bool) -> &'static str {
        if super::views::Filter::Continue.matches(self, resumable) {
            "Continue reading"
        } else {
            "Open book"
        }
    }
}

const LENGTH: usize = 31;

// FNV-1a over the version, identity and both flags detects accidental damage.
fn checksum(fields: &str) -> u32 {
    fields.bytes().fold(0x811c9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x01000193)
    })
}

fn encode(book: BookId, marks: Marks) -> String {
    let fields = format!(
        "1 {book} {}{}",
        u8::from(marks.favourite),
        u8::from(marks.finished)
    );
    format!("{fields} {:08x}\n", checksum(&fields))
}

fn decode(record: &str) -> Option<([u8; 16], Marks)> {
    let (fields, check) = record.strip_suffix('\n')?.rsplit_once(' ')?;
    let (id, flags) = fields.strip_prefix("1 ")?.split_once(' ')?;
    let id: [u8; 16] = id.as_bytes().try_into().ok()?;
    let [a @ b'0'..=b'1', b @ b'0'..=b'1'] = flags.as_bytes() else {
        return None;
    };
    if !id.iter().all(u8::is_ascii_hexdigit)
        || check.len() != 8
        || !check.bytes().all(|b| b.is_ascii_hexdigit())
        || u32::from_str_radix(check, 16).ok()? != checksum(fields)
    {
        return None;
    }
    Some((
        id,
        Marks {
            favourite: *a == b'1',
            finished: *b == b'1',
        },
    ))
}

// The host supplies a trusted root. Do not follow links inside it or let
// staging truncate a different file via a hard link. ESP-IDF FAT has no
// links and does not require lstat support.
fn inspect(path: &Path, directory: bool, writing: bool) -> io::Result<Option<fs::Metadata>> {
    #[cfg(target_os = "espidf")]
    let result = path.metadata();
    #[cfg(not(target_os = "espidf"))]
    let result = path.symlink_metadata();
    let meta = match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(all(unix, not(target_os = "espidf")))]
    if !directory && std::os::unix::fs::MetadataExt::nlink(&meta) > 1 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if cfg!(not(target_os = "espidf")) && writing && meta.permissions().readonly() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(Some(meta))
}

enum Record {
    Missing,
    Damaged,
    Valid(Marks),
}

// Distinguish a genuinely unmarked book from unreadable state. A valid
// record for a different book is a conflict, never a candidate for rotation.
fn read(path: &Path, id: &str, writing: bool) -> io::Result<Record> {
    let Some(meta) = inspect(path, false, writing)? else {
        return Ok(Record::Missing);
    };
    if meta.len() != LENGTH as u64 {
        return Ok(Record::Damaged);
    }
    let mut bytes = [0; LENGTH];
    fs::File::open(path)?.read_exact(&mut bytes)?;
    match std::str::from_utf8(&bytes).ok().and_then(decode) {
        Some((stored, marks)) if stored == id.as_bytes() => Ok(Record::Valid(marks)),
        Some(_) => Err(io::ErrorKind::InvalidData.into()),
        None => Ok(Record::Damaged),
    }
}

fn committed(path: &Path, id: &str, writing: bool) -> io::Result<Marks> {
    let primary = read(path, id, writing)?;
    // Before rotating, validate the backup even when the primary is good.
    if !writing && let Record::Valid(marks) = primary {
        return Ok(marks);
    }
    match (primary, read(&path.with_extension("bak"), id, writing)?) {
        (Record::Valid(marks), _) | (_, Record::Valid(marks)) => Ok(marks),
        (Record::Missing, Record::Missing) => Ok(Marks::default()),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// Read without writes. Missing records default to unmarked. A missing or
/// damaged primary can recover from .bak. A checksummed primary belonging
/// to another book is a conflict even if a matching backup exists. Report
/// conflicts and unrecoverable damage as InvalidData and propagate I/O errors.
pub fn load(root: &Path, book: BookId) -> io::Result<Marks> {
    let dir = root.join("library");
    if inspect(&dir, true, false)?.is_none() {
        return Ok(Marks::default());
    }
    let id = book.to_string();
    committed(&dir.join(format!("{id}.txt")), &id, false)
}

/// Commit both independent flags together under `root/library/<BookId>.txt`.
/// Refuse to rotate foreign records or overwrite unrecoverable state.
/// A torn staging file may safely be reused.
pub fn save(root: &Path, book: BookId, marks: Marks) -> io::Result<()> {
    let dir = root.join("library");
    let id = book.to_string();
    let path = dir.join(format!("{id}.txt"));
    if inspect(&dir, true, true)?.is_some() {
        committed(&path, &id, true)?;
        read(&path.with_extension("new"), &id, true)?;
    } else {
        fs::create_dir_all(dir)?;
    }
    fat::save(&path, &encode(book, marks), decode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::{Frame, Publication, TextReader, TextStyle};
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };

    const EPUB: &[u8] = include_bytes!("../../tests/fixtures/the-tide-clock.epub");
    const FAV: Marks = Marks {
        favourite: true,
        finished: false,
    };
    const BOTH: Marks = Marks {
        finished: true,
        ..FAV
    };

    struct State(PathBuf);

    impl State {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "sinopia-marks-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn path(&self, id: BookId) -> PathBuf {
            self.0.join("library").join(format!("{id}.txt"))
        }
    }

    impl Drop for State {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn book() -> BookId {
        Publication::open(EPUB).unwrap().book_id()
    }

    fn other() -> BookId {
        let font = include_bytes!("../../tests/fixtures/LiberationSerif-Regular.ttf");
        let frame = Frame::new(320, 480, 153600).unwrap();
        TextReader::new("Other book", font, &frame, TextStyle::new(20))
            .unwrap()
            .book_id()
    }

    #[test]
    fn both_marks_follow_copies_and_rename_and_can_be_cleared_independently() {
        let state = State::new();
        let id = book();
        assert_eq!(load(&state.0, id).unwrap(), Marks::default());
        assert!(!state.0.join("library").exists());
        let source = state.0.join("source.epub");
        let copy = state.0.join("copy.epub");
        let renamed = state.0.join("renamed.epub");
        fs::write(&source, EPUB).unwrap();
        fs::copy(&source, &copy).unwrap();
        save(&state.0, id, FAV).unwrap();
        assert_eq!(
            fs::read_to_string(state.path(id)).unwrap(),
            "1 9ad7e5a436520384 10 fa968790\n"
        );
        fs::rename(&source, &renamed).unwrap();
        let reopen = |path: &Path| {
            let bytes = fs::read(path).unwrap();
            Publication::open(&bytes[..]).unwrap().book_id()
        };
        for marks in [
            FAV,
            BOTH,
            Marks {
                favourite: false,
                ..BOTH
            },
            Marks::default(),
        ] {
            save(&state.0, reopen(&copy), marks).unwrap();
            assert_eq!(load(&state.0, reopen(&renamed)).unwrap(), marks);
            assert_eq!(load(&state.0, other()).unwrap(), Marks::default());
        }
        assert_eq!(fs::read(&copy).unwrap(), EPUB);
        assert_eq!(fs::read(&renamed).unwrap(), EPUB);
        let records = fs::read_dir(state.0.join("library"))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(records.len(), 2);
        assert!(
            records
                .iter()
                .all(|r| r.metadata().unwrap().len() == LENGTH as u64)
        );
    }

    #[test]
    fn interrupted_rotation_recovers_only_committed_state_and_retry_preserves_backup() {
        let state = State::new();
        let id = book();
        let path = state.path(id);
        let staged = path.with_extension("new");
        let backup = path.with_extension("bak");
        fs::create_dir(path.parent().unwrap()).unwrap();
        fs::write(&staged, encode(id, BOTH)).unwrap();
        assert_eq!(load(&state.0, id).unwrap(), Marks::default());
        save(&state.0, id, FAV).unwrap();
        let good = fs::read(&path).unwrap();
        save(&state.0, id, BOTH).unwrap();
        fs::rename(&path, &staged).unwrap(); // Lost power between FAT renames.
        assert_eq!(load(&state.0, id).unwrap(), FAV);
        assert!(!path.exists() && staged.exists());
        let mut damaged = good.clone();
        damaged[20] ^= 1; // A valid flag with a stale checksum.
        fs::write(&path, &damaged).unwrap();
        assert_eq!(load(&state.0, id).unwrap(), FAV);
        assert_eq!(fs::read(&path).unwrap(), damaged);
        fs::remove_file(&staged).unwrap();
        fs::create_dir(&staged).unwrap();
        assert!(save(&state.0, id, BOTH).is_err());
        assert_eq!(load(&state.0, id).unwrap(), FAV);
        fs::remove_dir(&staged).unwrap();
        fs::write(&staged, b"torn").unwrap();
        save(&state.0, id, BOTH).unwrap();
        assert_eq!(load(&state.0, id).unwrap(), BOTH);
        assert_eq!(fs::read(&backup).unwrap(), good);
        assert!(!staged.exists());
    }

    #[test]
    fn invalid_records_never_silently_reset_a_flag_or_trigger_a_write() {
        let state = State::new();
        let id = book();
        let path = state.path(id);
        fs::create_dir(path.parent().unwrap()).unwrap();
        let good = encode(id, BOTH);
        for len in 0..LENGTH {
            assert!(decode(&good[..len]).is_none());
        }
        for fields in [
            format!("1 {id} 02"),
            format!("2 {id} 11"),
            "1 000000000000000z 11".into(),
        ] {
            let invalid = format!("{fields} {:08x}\n", checksum(&fields));
            assert!(decode(&invalid).is_none());
        }
        for bad in [
            vec![0xff; LENGTH],
            b"1 11\n".to_vec(),
            format!("{good}x").into_bytes(),
        ] {
            fs::write(&path, &bad).unwrap();
            assert_eq!(
                load(&state.0, id).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert!(save(&state.0, id, FAV).is_err());
            assert_eq!(fs::read(&path).unwrap(), bad);
        }
        fs::File::create(&path).unwrap().set_len(1 << 24).unwrap();
        assert!(load(&state.0, id).is_err());
        fs::rename(&path, path.with_extension("bak")).unwrap();
        assert!(load(&state.0, id).is_err());
        assert!(save(&state.0, id, BOTH).is_err());
        assert!(!path.exists() && !path.with_extension("new").exists());
    }

    #[test]
    fn valid_foreign_records_are_never_applied_or_rotated_away() {
        let state = State::new();
        let (a, b) = (book(), other());
        let path = state.path(a);
        save(&state.0, b, BOTH).unwrap();
        let foreign = fs::read(state.path(b)).unwrap();
        for ext in ["txt", "bak", "new"] {
            let inserted = path.with_extension(ext);
            fs::write(&inserted, &foreign).unwrap();
            if ext == "new" {
                assert_eq!(load(&state.0, a).unwrap(), Marks::default());
            } else {
                assert_eq!(
                    load(&state.0, a).unwrap_err().kind(),
                    io::ErrorKind::InvalidData
                );
            }
            assert!(save(&state.0, a, FAV).is_err());
            assert_eq!(fs::read(&inserted).unwrap(), foreign);
            fs::remove_file(inserted).unwrap();
        }
        save(&state.0, a, FAV).unwrap();
        fs::write(path.with_extension("bak"), &foreign).unwrap();
        assert_eq!(load(&state.0, a).unwrap(), FAV);
        assert!(save(&state.0, a, BOTH).is_err());
        assert_eq!(fs::read(path.with_extension("bak")).unwrap(), foreign);
        fs::rename(&path, path.with_extension("bak")).unwrap();
        fs::write(&path, &foreign).unwrap();
        assert_eq!(
            load(&state.0, a).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(save(&state.0, a, BOTH).is_err());
        assert_eq!(fs::read(&path).unwrap(), foreign);
        assert_eq!(
            fs::read_to_string(path.with_extension("bak")).unwrap(),
            encode(a, FAV)
        );
        assert_eq!(load(&state.0, b).unwrap(), BOTH);
    }

    #[test]
    fn successful_and_failed_updates_leave_all_other_state_untouched() {
        let state = State::new();
        let id = book();
        let mut protected = Vec::new();
        for name in [
            format!("{id}.position"),
            format!("sizes/{id}.txt"),
            format!("typography/{id}.txt"),
            format!("statistics/{id}.txt"),
            "recent.ids".into(),
        ] {
            let path = state.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            for file in [path.with_extension("new"), path.with_extension("bak"), path] {
                fs::write(&file, b"protected").unwrap();
                protected.push(file);
            }
        }
        let dir = state.0.join("library");
        fs::write(&dir, b"blocked").unwrap();
        assert!(load(&state.0, id).is_err());
        assert!(save(&state.0, id, FAV).is_err());
        assert_eq!(fs::read(&dir).unwrap(), b"blocked");
        fs::remove_file(dir).unwrap();
        save(&state.0, id, FAV).unwrap();
        save(&state.0, id, BOTH).unwrap();
        fs::create_dir(state.path(id).with_extension("new")).unwrap();
        assert!(save(&state.0, id, Marks::default()).is_err());
        assert_eq!(load(&state.0, id).unwrap(), BOTH);
        for file in protected {
            assert_eq!(fs::read(file).unwrap(), b"protected");
        }
    }

    #[cfg(all(unix, not(target_os = "espidf")))]
    #[test]
    fn read_only_and_linked_paths_cannot_redirect_saves() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let state = State::new();
        let id = book();
        let path = state.path(id);
        let dir = path.parent().unwrap();
        save(&state.0, id, FAV).unwrap();
        let permissions = fs::metadata(dir).unwrap().permissions();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o555)).unwrap();
        let read = load(&state.0, id);
        let write = save(&state.0, id, BOTH);
        fs::set_permissions(dir, permissions).unwrap();
        assert_eq!(read.unwrap(), FAV);
        assert_eq!(write.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        let outside = state.0.join("other");
        fs::rename(&path, &outside).unwrap();
        for ext in ["txt", "bak", "new"] {
            let link = path.with_extension(ext);
            symlink(&outside, &link).unwrap();
            if ext != "new" {
                assert!(load(&state.0, id).is_err());
            }
            assert!(save(&state.0, id, BOTH).is_err());
            fs::remove_file(link).unwrap();
        }
        fs::hard_link(&outside, path.with_extension("new")).unwrap();
        assert!(save(&state.0, id, BOTH).is_err());
        assert_eq!(fs::read_to_string(&outside).unwrap(), encode(id, FAV));
        fs::remove_file(path.with_extension("new")).unwrap();
        fs::remove_dir(dir).unwrap();
        symlink(&state.0, dir).unwrap();
        assert!(save(&state.0, id, BOTH).is_err());
        assert!(!state.0.join(format!("{id}.txt")).exists());
    }
}
