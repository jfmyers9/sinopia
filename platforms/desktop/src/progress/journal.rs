//! One pending save per book and progress directory. A note is a retry
//! request only. The caller still checks the actual saved position.
use sinopia_core::{BookId, ReadingPosition};
use sinopia_storage::record;
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

// FNV-1a gives a stable directory key and detects accidental record damage.
fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    })
}

pub(super) fn root(current: &Path) -> Option<PathBuf> {
    // The progress directory may be unavailable when saving fails.
    let absolute = std::path::absolute(current).ok()?;
    let key = checksum(absolute.as_os_str().as_encoded_bytes());
    Some(
        super::state_dirs()?
            .0
            .join("recovery-v1")
            .join(format!("{key:016x}")),
    )
}

fn directory(path: &Path, create: bool) -> io::Result<()> {
    if create {
        fs::create_dir_all(path)?;
    }
    if !path.symlink_metadata()?.is_dir() {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn check_root(root: &Path, create: bool) -> io::Result<()> {
    if let Some(parent) = root.parent().filter(|p| p.ends_with("recovery-v1")) {
        directory(parent, create)?;
    }
    directory(root, create)
}

fn check_file(path: &Path) -> io::Result<()> {
    let metadata = match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    if !metadata.is_file() {
        return Err(ErrorKind::InvalidData.into());
    }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&metadata) != 1 {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn lock(root: &Path, create: bool) -> io::Result<File> {
    check_root(root, create)?;
    #[cfg(unix)]
    let file = File::open(root)?;
    #[cfg(not(unix))]
    let file = {
        let path = root.join("journal.lock");
        check_file(&path)?;
        File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?
    };
    file.try_lock()?;
    Ok(file)
}

fn encode(book: BookId, expected: Option<ReadingPosition>, target: ReadingPosition) -> String {
    let previous = expected.map(record::encode);
    let fields = format!(
        "1 {book} {} {}",
        previous.as_deref().unwrap_or("-"),
        record::encode(target)
    );
    format!("{fields} {:016x}\n", checksum(fields.as_bytes()))
}

pub(super) fn read(
    root: &Path,
    book: BookId,
) -> Option<(Option<ReadingPosition>, ReadingPosition)> {
    check_root(root, false).ok()?;
    let path = root.join(format!("{book}.pending"));
    check_file(&path).ok()?;
    // At most 104 bytes with two maximum-size positions. Bound the read
    // itself even if the file grows after opening.
    let mut note = String::with_capacity(105);
    File::open(path)
        .ok()?
        .take(105)
        .read_to_string(&mut note)
        .ok()?;
    let mut fields = note.split(' ');
    if fields.next()? != "1" || BookId::from_key(fields.next()?)? != book {
        return None;
    }
    let expected = match fields.next()? {
        "-" => None,
        value => Some(record::decode(value)?),
    };
    let target = record::decode(fields.next()?)?;
    // Require canonical positions, checksum, newline and no trailing data.
    (note == encode(book, expected, target)).then_some((expected, target))
}

pub(super) fn write(
    root: &Path,
    book: BookId,
    expected: Option<ReadingPosition>,
    target: ReadingPosition,
) -> io::Result<()> {
    let _lock = lock(root, true)?;
    let path = root.join(format!("{book}.pending"));
    check_file(&path)?;
    // The lock lets us reclaim a single abandoned staging name. Never
    // follow a link or truncate an existing file to stage a replacement.
    let temp = path.with_extension("tmp");
    check_file(&temp)?;
    match fs::remove_file(&temp) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut file = File::create_new(&temp)?;
    let result = file
        .write_all(encode(book, expected, target).as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result?;
    #[cfg(unix)]
    _lock.sync_all()?;
    Ok(())
}

pub(super) fn clear(
    root: &Path,
    book: BookId,
    expected: Option<ReadingPosition>,
    target: ReadingPosition,
) {
    let Ok(_lock) = lock(root, false) else { return };
    if read(root, book) == Some((expected, target)) {
        let _ = fs::remove_file(root.join(format!("{book}.pending")));
        #[cfg(unix)]
        let _ = _lock.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: ReadingPosition = ReadingPosition {
        chapter: None,
        byte_offset: 0,
    };
    const LAST: ReadingPosition = ReadingPosition {
        chapter: Some(u32::MAX),
        byte_offset: u64::MAX,
    };

    #[test]
    fn namespaces_by_absolute_progress_path() {
        let path = Path::new("progress");
        assert_eq!(root(path), root(&std::path::absolute(path).unwrap()));
        if super::super::state_dirs().is_some() {
            assert_ne!(root(path), root(Path::new("other")));
        }
    }

    #[test]
    fn restart_recovers_latest_complete_note_and_stale_clear_is_harmless() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("recovery-v1/key");
        let book = BookId::for_text("first");
        assert_eq!(read(&root, book), None);
        assert!(!root.exists());
        write(&root, book, None, FIRST).unwrap();
        fs::write(root.join(format!("{book}.tmp")), "partial").unwrap();
        assert_eq!(read(&root, book), Some((None, FIRST)));
        write(&root, book, Some(LAST), LAST).unwrap();
        clear(&root, book, None, FIRST);
        clear(&root, book, None, LAST);
        clear(&root, book, Some(LAST), FIRST);
        assert_eq!(read(&root, book), Some((Some(LAST), LAST)));
        clear(&root, book, Some(LAST), LAST);
        assert_eq!(read(&root, book), None);
    }

    #[test]
    fn rejects_damaged_or_misdirected_notes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let book = BookId::for_text("mine");
        let path = root.join(format!("{book}.pending"));
        let note = encode(book, None, FIRST);
        for invalid in [
            encode(BookId::for_text("other"), None, FIRST),
            note.replace("1:-:0", "1:-:1"),
            note.trim_end().to_owned(),
            format!("{note}{}", "a".repeat(4096)),
        ] {
            fs::write(&path, invalid).unwrap();
            assert_eq!(read(root, book), None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_and_lock_contention() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let book = BookId::for_text("mine");
        write(root, book, None, FIRST).unwrap();
        let guard = lock(root, false).unwrap();
        assert!(write(root, book, None, LAST).is_err());
        clear(root, book, None, FIRST);
        assert_eq!(read(root, book), Some((None, FIRST)));
        drop(guard);
        let path = root.join(format!("{book}.pending"));
        let external = root.join("other");
        fs::rename(&path, &external).unwrap();
        symlink(&external, &path).unwrap();
        assert_eq!(read(root, book), None);
        assert!(write(root, book, None, LAST).is_err());
        assert_eq!(
            fs::read_to_string(external).unwrap(),
            encode(book, None, FIRST)
        );
        symlink(root, root.join("recovery-v1")).unwrap();
        assert!(write(&root.join("recovery-v1/key"), book, None, LAST).is_err());
        assert!(!root.join("key").exists());
    }
}
