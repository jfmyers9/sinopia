//! One writer on a mounted volume. FAT need not support hard links or
//! rename-without-replace. Use exclusive creation even after preflight.
//! Power loss can leave a partial slot, which the next run will refuse.
use super::{Result, Set, Source, same_file};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::Path,
};

const CHUNK: usize = 16 * 1024;

struct Pending<'a> {
    path: &'a Path,
    file: File,
    keep: bool,
}

impl<'a> Pending<'a> {
    fn create(path: &'a Path) -> io::Result<Self> {
        let file = File::create_new(path)?;
        Ok(Self {
            path,
            file,
            keep: false,
        })
    }

    fn owns_path(&self) -> io::Result<bool> {
        Ok(same_file(
            &self.file.metadata()?,
            &self.path.symlink_metadata()?,
        ))
    }

    fn write_and_verify(&mut self, source: &Source) -> Result<()> {
        // Rewind explicitly because the FileReader clones can share a cursor.
        let mut input = &source.file;
        let size = source.metadata.len() as usize; // Each file fits signed 32-bit seeks.
        let chunks = || (0..size).step_by(CHUNK).map(|at| (size - at).min(CHUNK));
        let mut buffer = [0; CHUNK];
        let mut actual = [0; CHUNK];
        input.rewind()?;
        for len in chunks() {
            input.read_exact(&mut buffer[..len])?;
            self.file.write_all(&buffer[..len])?;
        }
        self.file.sync_all()?;

        input.rewind()?;
        self.file.rewind()?;
        for len in chunks() {
            input.read_exact(&mut buffer[..len])?;
            self.file.read_exact(&mut actual[..len])?;
            if actual[..len] != buffer[..len] {
                return Err("Installed bytes differ from the source.".into());
            }
        }
        if input.read(&mut [0])? != 0 || self.file.read(&mut [0])? != 0 {
            return Err("Dictionary file grew during installation.".into());
        }
        Ok(())
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if !self.keep
            && matches!(self.owns_path(), Ok(true))
            && let Err(error) = fs::remove_file(self.path)
        {
            eprintln!("Could not remove an incomplete dictionary file ({error}).");
        }
    }
}

pub(super) fn copy(set: &Set, root: &Path, base: &str) -> Result<()> {
    if !root.symlink_metadata()?.is_dir() {
        return Err("Expected an existing state directory without a symbolic link.".into());
    }
    let file = |ext: &str| root.join(format!("{base}.{ext}"));
    let mut parts = vec![(file(set.data_ext), &set.data), (file("idx"), &set.index)];
    if let Some(syn) = &set.syn {
        parts.push((file("syn"), syn));
    }
    parts.push((file("ifo"), &set.ifo));
    for path in ["ifo", "idx", "dict", "dict.dz", "syn"].map(file) {
        match path.symlink_metadata() {
            Ok(_) => return Err("Dictionary slot is not empty. Choose another slot.".into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }

    // Publish .ifo last, after both larger files are synced and read back.
    let mut pending = Vec::with_capacity(parts.len());
    for (path, source) in &parts {
        let mut output = Pending::create(path)?;
        output.write_and_verify(source)?;
        pending.push(output);
    }
    for (output, (_, source)) in pending.iter().zip(&parts) {
        let now = source.file.metadata()?;
        if !output.owns_path()?
            || now.len() != source.metadata.len()
            || now.modified().ok() != source.metadata.modified().ok()
        {
            return Err("Dictionary files changed during installation.".into());
        }
    }
    for output in &mut pending {
        output.keep = true;
    }
    Ok(())
}

#[cfg(all(test, unix))]
#[test]
fn racing_creation_and_replacement_survive_rollback() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("dictionary.idx");
    let pending = Pending::create(&path).unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(&path, "other writer").unwrap();
    assert!(Pending::create(&path).is_err());
    drop(pending);
    assert_eq!(fs::read(&path).unwrap(), b"other writer");
}
