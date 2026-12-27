//! Remember a user-selected path locally. A saved path is never authority
//! to write: reconnect validates the folder again and every change is reviewed.
use super::{Kind, Path, PathBuf, io};
use std::{
    fs,
    io::{Read, Write},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Profile {
    pub path: PathBuf,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl Profile {
    pub fn inspect(path: &Path) -> io::Result<Self> {
        let meta = path.symlink_metadata()?;
        if !meta.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            path: path.canonicalize()?,
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino()),
        })
    }

    pub fn check(&self) -> io::Result<()> {
        if Self::inspect(&self.path)? != *self {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(())
    }

    // A path alone is not enough evidence that a missing highlight was
    // deleted. In particular two different cards can mount under /Volumes
    // with the same label. Do not create identity files on the reader.
    pub(super) fn agreement_id(&self) -> io::Result<sinopia_core::BookId> {
        self.check()?;
        let path = self.path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        let created = self
            .path
            .symlink_metadata()?
            .created()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos());
        #[cfg(unix)]
        let (device, file) = self.identity;
        #[cfg(not(unix))]
        let (device, file) = (0u64, 0u64);
        Ok(sinopia_core::BookId::for_text(&format!(
            "{device}/{file}/{created:?}/{path}"
        )))
    }

    fn file(dir: &Path, kind: Kind) -> PathBuf {
        dir.join(format!("reader-{}-v1", kind.key()))
    }

    pub fn load(dir: &Path, kind: Kind) -> Option<Self> {
        let path = Self::file(dir, kind);
        if !path.symlink_metadata().ok()?.is_file() {
            return None;
        }
        let mut text = String::new();
        fs::File::open(path)
            .ok()?
            .take(8193)
            .read_to_string(&mut text)
            .ok()?;
        if text.len() > 8192 || text.contains(['\0', '\r']) {
            return None;
        }
        let (key, path) = text.split_once('\n')?;
        if path.contains('\n') || !Path::new(path).is_absolute() {
            return None;
        }
        #[cfg(unix)]
        let identity = {
            let (dev, ino) = key.split_once(' ')?;
            (dev.parse().ok()?, ino.parse().ok()?)
        };
        #[cfg(not(unix))]
        if key != "path" {
            return None;
        }
        Some(Self {
            path: path.into(),
            #[cfg(unix)]
            identity,
        })
    }

    pub fn remember(&self, dir: &Path, kind: Kind) -> io::Result<()> {
        #[cfg(unix)]
        let key = format!("{} {}", self.identity.0, self.identity.1);
        #[cfg(not(unix))]
        let key = "path";
        let raw = self.path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        if raw.contains(['\n', '\r']) || raw.len() + key.len() + 1 > 8192 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        write!(file, "{key}\n{raw}")?;
        file.as_file().sync_all()?;
        file.persist(Self::file(dir, kind))?;
        Ok(())
    }

    pub fn forget(dir: &Path, kind: Kind) -> io::Result<()> {
        fs::remove_file(Self::file(dir, kind))
    }
}

// Resolve even a not-yet-created destination before accepting a state
// folder. A Desktop path through a symlink may lead back onto the reader.
pub(super) fn separate(root: &Path, dir: &Path) -> io::Result<()> {
    let root = root.canonicalize()?;
    let dir = std::path::absolute(dir)?;
    if dir
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for ancestor in dir.ancestors() {
        match ancestor.canonicalize() {
            Ok(path) => {
                let target = path.join(dir.strip_prefix(ancestor).unwrap());
                if target.starts_with(&root) || root.starts_with(&target) {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                return Ok(());
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::InvalidInput.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remembered_folder_is_local_forgettable_and_rechecked() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("Sinopia");
        let config = temp.path().join("config");
        fs::create_dir(&state).unwrap();
        let profile = Profile::inspect(&state).unwrap();
        profile.remember(&config, Kind::X4).unwrap();
        assert_eq!(Profile::load(&config, Kind::X4), Some(profile.clone()));
        assert_eq!(Profile::load(&config, Kind::Kindle), None);
        assert_eq!(fs::read_dir(&state).unwrap().count(), 0);
        fs::rename(&state, temp.path().join("old")).unwrap();
        assert!(profile.check().is_err());
        #[cfg(unix)]
        {
            fs::create_dir(&state).unwrap();
            assert!(profile.check().is_err());
        }
        Profile::forget(&config, Kind::X4).unwrap();
        assert_eq!(Profile::load(&config, Kind::X4), None);
    }
}
