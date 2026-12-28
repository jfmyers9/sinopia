//! Per-library folder choices. Never infer permission to walk subfolders
//! from a previously opened document or another library's preferences.
use sinopia_core::BookId;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const SAVE: &str = "Cannot save folder choices";
const CHANGED: &str = "Folders changed. Reopen the library.";
const UNREADABLE: &str = "Cannot read folder choices. Check the library state folder.";
const MAX_EXTRA: usize = 16;
const MAX_PATH: usize = 8192;
const MAX_RECORD: u64 = ((MAX_EXTRA + 1) * (MAX_PATH + 1) + 2) as u64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sources {
    pub recursive: bool,
    pub folders: Vec<PathBuf>,
}

pub(crate) enum Edit {
    Watch(PathBuf),
    Remove(PathBuf),
    ToggleSubfolders,
}

fn valid(path: &Path) -> Option<&str> {
    path.to_str()
        .filter(|s| path.is_absolute() && s.len() <= MAX_PATH && !s.contains(['\n', '\r', '\0']))
}

fn record(dir: &Path, root: &str) -> PathBuf {
    dir.join(format!("library-folders-v1-{}", BookId::for_text(root)))
}

// A dangling link is an unreadable record, never an absent one. Reject
// special files before a read or lock can block the event loop.
fn open_state(path: &Path, options: &mut fs::OpenOptions) -> io::Result<fs::File> {
    match path.symlink_metadata() {
        Ok(meta) if !meta.is_file() => return Err(io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

impl Sources {
    pub fn load(dir: Option<&Path>, root: &Path) -> io::Result<Self> {
        let (Some(dir), Some(key)) = (dir, valid(root)) else {
            return Ok(Self::default());
        };
        Self::read(&record(dir, key), key)
    }

    fn read(path: &Path, key: &str) -> io::Result<Self> {
        let mut text = String::new();
        match open_state(path, fs::File::options().read(true)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            file => file?.take(MAX_RECORD + 1).read_to_string(&mut text)?,
        };
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid library folders");
        let mut lines = text.lines();
        if text.len() as u64 > MAX_RECORD || !text.ends_with('\n') || lines.next() != Some(key) {
            return Err(invalid());
        }
        let recursive = match lines.next() {
            Some("1") => true,
            Some("0") => false,
            _ => return Err(invalid()),
        };
        let mut folders = Vec::new();
        for line in lines {
            let path = PathBuf::from(line);
            if folders.len() == MAX_EXTRA
                || valid(&path).is_none()
                || path == Path::new(key)
                || folders.contains(&path)
            {
                return Err(invalid());
            }
            folders.push(path);
        }
        Ok(Self { recursive, folders })
    }

    pub fn edited(
        &self,
        edit: Edit,
        dir: Option<&Path>,
        root: &Path,
    ) -> Result<Self, &'static str> {
        let key = valid(root).ok_or("Cannot save this library path")?;
        let mut next = self.clone();
        match edit {
            Edit::Watch(folder) => {
                if !folder.is_dir() || !folder.is_absolute() {
                    return Err("Choose an available folder");
                }
                let folder = folder
                    .canonicalize()
                    .map_err(|_| "Cannot access this folder")?;
                if valid(&folder).is_none() {
                    return Err("Cannot save this folder path");
                }
                if root.canonicalize().as_ref().ok() == Some(&folder)
                    || next.folders.contains(&folder)
                {
                    return Err("Already watching this folder");
                }
                if next.folders.len() == MAX_EXTRA {
                    return Err("Up to 16 additional folders");
                }
                next.folders.push(folder);
            }
            Edit::Remove(folder) => {
                let i = next
                    .folders
                    .iter()
                    .position(|p| p == &folder)
                    .ok_or("Folder no longer watched")?;
                next.folders.remove(i);
            }
            Edit::ToggleSubfolders => next.recursive = !next.recursive,
        }
        if let Some(dir) = dir {
            self.commit(dir, key, &next)?;
        }
        Ok(next)
    }

    // Lock a stable sibling because publication replaces the record.
    // Never silently apply a recursion toggle to roots the user didn't see.
    fn commit(&self, dir: &Path, key: &str, next: &Self) -> Result<(), &'static str> {
        fs::create_dir_all(dir).map_err(|_| SAVE)?;
        let path = record(dir, key);
        let lock = open_state(
            &path.with_extension("lock"),
            fs::File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false),
        )
        .map_err(|_| SAVE)?;
        lock.try_lock().map_err(|_| "Folders busy. Try again.")?;
        if Self::read(&path, key).map_err(|_| UNREADABLE)? != *self {
            return Err(CHANGED);
        }
        next.save(dir, key, &path).map_err(|_| SAVE)
    }

    fn save(&self, dir: &Path, key: &str, path: &Path) -> io::Result<()> {
        let mut stage = tempfile::NamedTempFile::new_in(dir)?;
        writeln!(stage, "{key}\n{}", u8::from(self.recursive))?;
        for folder in &self.folders {
            writeln!(stage, "{}", folder.display())?;
        }
        stage.as_file().sync_all()?;
        stage.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::catalog::Catalog;

    #[test]
    fn scope_choices_to_one_library_and_reject_incomplete_or_wrong_records() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("one");
        let extra = dir.path().join("東京 Books");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&extra).unwrap();
        let state = Some(dir.path());
        let saved = Sources::default()
            .edited(Edit::Watch(extra.clone()), state, &root)
            .unwrap()
            .edited(Edit::ToggleSubfolders, state, &root)
            .unwrap();
        assert!(
            saved
                .edited(Edit::Watch(extra.clone()), state, &root)
                .is_err()
        );
        assert!(
            saved
                .edited(Edit::Watch(root.clone()), state, &root)
                .is_err()
        );
        assert_eq!(Sources::load(state, &root).unwrap(), saved);
        assert_eq!(Sources::load(state, &extra).unwrap(), Sources::default());
        let key = root.to_str().unwrap();
        let file = record(dir.path(), key);
        for bad in [
            format!("{key}\n1\n/partial"),
            format!("{key}\n1\nrelative\n"),
            "/wrong\n1\n".into(),
            "a".repeat(MAX_RECORD as usize + 1),
        ] {
            fs::write(&file, bad).unwrap();
            assert!(Sources::load(state, &root).is_err());
        }
    }

    #[test]
    fn stale_folder_edits_require_a_reload_and_preserve_offline_roots() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("books");
        let extra = dir.path().join("extra");
        let state = dir.path().join("state");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&extra).unwrap();
        let open = || Catalog::new(root.clone(), Some(state.clone()));
        let mut writer = open();
        let mut stale = open();
        writer.edit_sources(Edit::Watch(extra.clone())).unwrap();
        let error = stale.edit_sources(Edit::ToggleSubfolders).unwrap_err();
        assert_eq!(error, CHANGED);
        assert_eq!(stale.sources, Sources::default());
        assert_eq!(open().sources, writer.sources);

        // Existing folders may be offline during an edit. Keep them without
        // requiring a fresh filesystem lookup or an implicit removal.
        fs::rename(&extra, dir.path().join("offline")).unwrap();
        let mut fresh = open();
        fresh.edit_sources(Edit::ToggleSubfolders).unwrap();
        let saved = open().sources;
        assert!(saved.recursive);
        assert_eq!(saved.folders, writer.sources.folders);
        assert!(
            writer
                .edit_sources(Edit::Remove(saved.folders[0].clone()))
                .is_err()
        );
        assert_eq!(open().sources, saved);
    }

    #[test]
    fn fallback_after_a_failed_read_must_not_replace_the_record() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("books");
        fs::create_dir(&root).unwrap();
        let file = record(dir.path(), root.to_str().unwrap());
        let bytes = b"broken folder record";
        fs::write(&file, bytes).unwrap();
        let mut catalog = Catalog::new(root, Some(dir.path().into()));
        assert_eq!(catalog.sources, Sources::default());
        assert_eq!(
            catalog.edit_sources(Edit::ToggleSubfolders),
            Err(UNREADABLE)
        );
        assert_eq!(catalog.sources, Sources::default());
        assert_eq!(fs::read(&file).unwrap(), bytes);
    }

    #[test]
    fn busy_writer_blocks_only_the_matching_library_and_leaves_disk_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("books");
        let state = Some(dir.path());
        let path = record(dir.path(), root.to_str().unwrap());
        let lock = fs::File::create(path.with_extension("lock")).unwrap();
        lock.try_lock().unwrap();
        let sources = Sources::default();
        assert!(
            sources
                .edited(Edit::ToggleSubfolders, state, &root)
                .is_err()
        );
        assert!(!path.exists());
        sources
            .edited(Edit::ToggleSubfolders, state, &dir.path().join("other"))
            .unwrap();
        drop(lock);
        sources
            .edited(Edit::ToggleSubfolders, state, &root)
            .unwrap();
        assert!(Sources::load(state, &root).unwrap().recursive);
    }

    #[cfg(unix)]
    #[test]
    fn dangling_preferences_link_is_not_a_fresh_library() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("books");
        let state = Some(dir.path());
        let path = record(dir.path(), root.to_str().unwrap());
        let target = dir.path().join("offline");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(Sources::load(state, &root).is_err());
        assert_eq!(
            Sources::default().edited(Edit::ToggleSubfolders, state, &root),
            Err(UNREADABLE)
        );
        assert_eq!(fs::read_link(&path).unwrap(), target);
    }
}
