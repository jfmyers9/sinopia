//! Single-writer FAT rotation. Only .marks and .bak are committed. Every
//! rename targets a vacant name and runs with all file handles closed.
use super::{BookId, Mark, Marks, Path, PathBuf, record};
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
};

fn inspect(path: &Path, directory: bool, writing: bool) -> io::Result<Option<fs::Metadata>> {
    // The device FAT filesystem has no links or lstat requirement.
    #[cfg(target_os = "espidf")]
    let result = path.metadata();
    #[cfg(not(target_os = "espidf"))]
    let result = path.symlink_metadata();
    let meta = match result {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
        return Err(ErrorKind::InvalidData.into());
    }
    #[cfg(all(unix, not(target_os = "espidf")))]
    if !directory && std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
        return Err(ErrorKind::InvalidData.into());
    }
    if cfg!(not(target_os = "espidf")) && writing && meta.permissions().readonly() {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(Some(meta))
}

fn path(root: &Path, id: BookId, writing: bool) -> io::Result<PathBuf> {
    let dir = root.join("annotations");
    inspect(root, true, writing)?;
    if inspect(&dir, true, writing)?.is_none() && writing {
        fs::create_dir_all(&dir)?;
    }
    Ok(dir.join(format!("{id}.marks")))
}

fn read(path: &Path, id: BookId, writing: bool) -> io::Result<Option<Vec<Mark>>> {
    let Some(meta) = inspect(path, false, writing)? else {
        return Ok(None);
    };
    if meta.len() > record::MAX_BYTES as u64 {
        return Err(ErrorKind::InvalidData.into());
    }
    let len = meta.len() as usize;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| ErrorKind::OutOfMemory)?;
    bytes.resize(len, 0);
    let mut file = File::open(path)?;
    file.read_exact(&mut bytes)?;
    if file.read(&mut [0])? != 0 {
        return Err(ErrorKind::InvalidData.into());
    }
    record::decode(id, &bytes).map(Some)
}

pub(super) fn load(root: &Path, id: BookId) -> io::Result<Vec<Mark>> {
    let path = path(root, id, false)?;
    match read(&path, id, false)? {
        Some(entries) => Ok(entries),
        None => Ok(read(&path.with_extension("bak"), id, false)?.unwrap_or_default()),
    }
}

pub(super) fn commit<'a>(marks: &Marks, next: impl Iterator<Item = &'a Mark>) -> io::Result<()> {
    let target = path(&marks.root, marks.id, true)?;
    let backup = target.with_extension("bak");
    // Recheck the snapshot before editing. A different handle may have
    // committed since load. Never rotate a foreign or damaged backup.
    let primary = read(&target, marks.id, true)?;
    let rotate = primary.is_some();
    let current = if rotate {
        primary
    } else {
        read(&backup, marks.id, true)?
    };
    if current.as_deref().unwrap_or_default() != marks.entries() {
        return Err(ErrorKind::InvalidData.into());
    }
    drop(current);
    let prune = rotate && read(&backup, marks.id, true)?.is_some();
    let bytes = record::encode(marks.id, next)?;
    let (stage, mut file) = create_stage(&target)?;
    let result = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| {
        verify(&stage, &bytes)?;
        if prune {
            fs::remove_file(&backup)?;
        }
        if rotate {
            fs::rename(&target, &backup)?;
        }
        fs::rename(&stage, &target)
    });
    if result.is_err() {
        let _ = fs::remove_file(stage);
    }
    result
}

// Skip abandoned writes without reusing or truncating an unknown file.
fn create_stage(target: &Path) -> io::Result<(PathBuf, File)> {
    for index in 0..8 {
        let stage = target.with_extension(format!("tmp{index}"));
        match File::create_new(&stage) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            result => return Ok((stage, result?)),
        }
    }
    Err(ErrorKind::StorageFull.into())
}

fn verify(stage: &Path, expected: &[u8]) -> io::Result<()> {
    let mut file = File::open(stage)?;
    let mut buf = [0; 512];
    for chunk in expected.chunks(buf.len()) {
        file.read_exact(&mut buf[..chunk.len()])?;
        if &buf[..chunk.len()] != chunk {
            return Err(ErrorKind::InvalidData.into());
        }
    }
    if file.read(&mut [0])? != 0 {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(())
}
