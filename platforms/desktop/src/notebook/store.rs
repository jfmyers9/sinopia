//! A local-only change is one atomic replacement. For a change to the
//! exchange set, stage the whole next notebook before replacing .marks.
//! Its shared fields are then the commit witness, including after a crash.
use super::{BookId, Entry, Mark, Marks, record};
use std::{
    fs::{self, File},
    io::{self, ErrorKind::*, Read, Write},
    path::Path,
};

pub(super) const DIR: &str = "notebook-v1";
const SCAN_LIMIT: usize = 65_536;

pub(super) fn inspect(
    path: &Path,
    directory: bool,
    write: bool,
) -> io::Result<Option<fs::Metadata>> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == NotFound => return Ok(None),
        result => result?,
    };
    if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
        return Err(InvalidData.into());
    }
    #[cfg(unix)]
    if !directory && std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
        return Err(InvalidData.into());
    }
    if write && meta.permissions().readonly() {
        return Err(PermissionDenied.into());
    }
    Ok(Some(meta))
}

/// Include legacy-only and interrupted books. Never follow or open a
/// discovered file here. A library scan can load one book per step.
#[cfg(any(target_os = "macos", test))]
pub fn book_ids(root: &Path) -> io::Result<Vec<BookId>> {
    book_ids_while(root, &|| false)
}

pub fn book_ids_while(root: &Path, cancelled: &impl Fn() -> bool) -> io::Result<Vec<BookId>> {
    let mut ids = Vec::new();
    if inspect(root, true, false)?.is_none() {
        return Ok(ids);
    }
    let mut remaining = SCAN_LIMIT;
    for (dir, extensions) in [
        (DIR, ["notes", "pending"]),
        ("annotations", ["marks", "bak"]),
    ] {
        let path = root.join(dir);
        if inspect(&path, true, false)?.is_none() {
            continue;
        }
        for entry in fs::read_dir(path)? {
            if cancelled() {
                return Err(Interrupted.into());
            }
            remaining = remaining.checked_sub(1).ok_or(FileTooLarge)?;
            let entry = entry?;
            let name = entry.file_name();
            if let Some((stem, ext)) = name.to_str().and_then(|s| s.split_once('.'))
                && extensions.contains(&ext)
                && let Some(id) = BookId::from_key(stem)
                && entry.file_type()?.is_file()
            {
                ids.try_reserve(1).map_err(|_| OutOfMemory)?;
                ids.push(id);
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

pub(super) fn lock(root: &Path) -> io::Result<File> {
    inspect(root, true, true)?;
    let dir = root.join(DIR);
    if inspect(&dir, true, true)?.is_none() {
        fs::create_dir_all(&dir)?;
        inspect(&dir, true, true)?;
    }
    #[cfg(unix)]
    let file = File::open(dir)?;
    #[cfg(not(unix))]
    let file = {
        let path = dir.join("notebook.lock");
        inspect(&path, false, true)?;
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

fn read(id: BookId, path: &Path, write: bool) -> io::Result<Option<(u64, Vec<Entry>)>> {
    bytes(path, write, record::MAX_BYTES)?
        .map(|data| record::decode(id, &data))
        .transpose()
}

pub(super) fn bytes(path: &Path, write: bool, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let Some(meta) = inspect(path, false, write)? else {
        return Ok(None);
    };
    if meta.len() > limit as u64 {
        return Err(InvalidData.into());
    }
    let len = meta.len() as usize;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| OutOfMemory)?;
    bytes.resize(len, 0);
    let mut file = File::open(path)?;
    file.read_exact(&mut bytes)?;
    if file.read(&mut [0])? != 0 {
        return Err(InvalidData.into());
    }
    Ok(Some(bytes))
}

fn subset(rows: &[Entry]) -> impl Iterator<Item = &Mark> {
    rows.iter().filter(|e| e.shared).map(|e| &e.mark)
}

pub(super) fn load(root: &Path, id: BookId, marks: &Marks, write: bool) -> io::Result<Vec<Entry>> {
    let dir = root.join(DIR);
    if inspect(&dir, true, write)?.is_none() {
        return Ok(Vec::new());
    }
    let path = dir.join(format!("{id}.notes"));
    let pending = path.with_extension("pending");
    if let Some((before, rows)) = read(id, &pending, write)? {
        if subset(&rows).eq(marks.entries()) {
            if write {
                inspect(&path, false, true)?;
                fs::rename(&pending, &path)?;
            }
            return Ok(rows);
        }
        if record::fingerprint(marks.entries()) != before {
            // A third state after an interrupted commit cannot be interpreted
            // safely as either a confirmed edit or an exchange. Preserve both.
            return Err(InvalidData.into());
        }
        if write {
            fs::remove_file(&pending)?;
        }
    }
    Ok(read(id, &path, write)?
        .map(|(_, rows)| rows)
        .unwrap_or_default())
}

pub(super) fn save(root: &Path, id: BookId, rows: &[Entry], marks: &mut Marks) -> io::Result<()> {
    let bytes = record::encode(id, marks.entries(), rows)?;
    publish(root, id, rows, marks, &bytes, None)
}

fn stage(dir: &Path, data: &[u8]) -> io::Result<tempfile::NamedTempFile> {
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    Ok(file)
}

// Only a confirmed recovery with a durable archive may supersede a
// conflicting pending record. Prepare its rollback before publication.
pub(super) fn publish(
    root: &Path,
    id: BookId,
    rows: &[Entry],
    marks: &mut Marks,
    bytes: &[u8],
    previous_pending: Option<&[u8]>,
) -> io::Result<()> {
    let dir = root.join(DIR);
    let path = dir.join(format!("{id}.notes"));
    let next = stage(&dir, bytes)?;
    let change_marks = !subset(rows).eq(marks.entries());
    if previous_pending.is_none() && !change_marks {
        next.persist(path).map_err(|e| e.error)?;
    } else {
        let pending = path.with_extension("pending");
        let rollback = previous_pending.map(|data| stage(&dir, data)).transpose()?;
        if rollback.is_some() {
            next.persist(&pending).map_err(|e| e.error)?;
        } else {
            next.persist_noclobber(&pending).map_err(|e| e.error)?;
        }
        // If the selected shared rows already match, the newly installed
        // pending file itself commits the choice. Otherwise .marks commits it.
        if change_marks {
            let mut publish = || -> io::Result<()> {
                #[cfg(unix)]
                File::open(&dir)?.sync_all()?;
                marks.replace_with(subset(rows))
            };
            if let Err(e) = publish() {
                if let Some(original) = rollback {
                    original.persist(&pending).map_err(|e| e.error)?;
                } else {
                    fs::remove_file(&pending)?;
                }
                return Err(e);
            }
        }
        // Once .marks commits, a matching .pending is itself a valid
        // notebook. A failed final rename is retried at the next edit.
        let _ = fs::rename(&pending, path);
    }
    #[cfg(unix)]
    let _ = File::open(&dir).and_then(|f| f.sync_all());
    Ok(())
}
