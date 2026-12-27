//! Per-library folder choices. Never infer permission to walk subfolders
//! from a previously opened document or another library's preferences.
use sinopia_core::BookId;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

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

impl Sources {
    pub fn load(dir: Option<&Path>, root: &Path) -> io::Result<Self> {
        let (Some(dir), Some(key)) = (dir, valid(root)) else {
            return Ok(Self::default());
        };
        let mut text = String::new();
        match fs::File::open(record(dir, key)) {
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
                || path == root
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
            next.save(dir, key)
                .map_err(|_| "Cannot save folder choices")?;
        }
        Ok(next)
    }

    fn save(&self, dir: &Path, key: &str) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let mut stage = tempfile::NamedTempFile::new_in(dir)?;
        writeln!(stage, "{key}\n{}", u8::from(self.recursive))?;
        for folder in &self.folders {
            writeln!(stage, "{}", folder.display())?;
        }
        stage.as_file().sync_all()?;
        stage.persist(record(dir, key))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
