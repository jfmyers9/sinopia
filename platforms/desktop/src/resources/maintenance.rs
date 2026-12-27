//! A destructive request names a particular set that was shown in Settings.
//! Check it under the resource lock and again after lengthy validation. Never
//! recursively delete a directory that may contain unrelated files.
use super::*;

#[derive(Debug, PartialEq)]
pub struct Menu {
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
    pub tokens: Vec<String>,
}

fn changed() -> Error {
    Error::other("The installed copy changed. Check the list and try again.")
}

fn stamp(path: &Path) -> io::Result<String> {
    let meta = path.symlink_metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(format!(
            "{}-{}-{}-{}",
            meta.dev(),
            meta.ino(),
            meta.ctime(),
            meta.ctime_nsec()
        ))
    }
    #[cfg(not(unix))]
    Ok(format!("{}-{:?}", meta.len(), meta.modified()?))
}

impl Item {
    fn folder(&self) -> io::Result<&Path> {
        self.path.parent().ok_or_else(changed)
    }

    fn files(&self) -> impl Iterator<Item = PathBuf> + '_ {
        let dictionary = self.path.extension().is_some_and(|s| s == "ifo");
        std::iter::once(self.path.clone()).chain(
            DICTIONARY[1..]
                .iter()
                .filter(move |_| dictionary)
                .map(|(ext, _)| self.path.with_extension(ext)),
        )
    }

    fn token(&self) -> io::Result<String> {
        let mut token = format!("{}-{}", self.enabled, stamp(self.folder()?)?);
        for file in self.files() {
            token.push('/');
            token.push_str(&stamp(&file)?);
        }
        Ok(token)
    }

    fn check(&self, token: &str) -> io::Result<()> {
        let folder = self.folder()?;
        if !folder.symlink_metadata()?.is_dir() || self.token()? != token {
            return Err(changed());
        }
        let count = self.files().count();
        let mut entries = fs::read_dir(folder)?;
        for _ in 0..count {
            let entry = entries.next().ok_or_else(changed)??;
            let path = entry.path();
            let metadata = path.symlink_metadata()?;
            if !metadata.is_file() || !self.files().any(|f| f == path) {
                return Err(changed());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if metadata.nlink() != 1 {
                    return Err(Error::other("Cannot change a linked resource file."));
                }
            }
        }
        if entries.next().is_some() {
            return Err(Error::other(
                "Unexpected files in the installed copy. Check its folder first.",
            ));
        }
        Ok(())
    }
}

pub fn menu(root: &Path, kind: Kind) -> io::Result<Menu> {
    let mut items = inventory(root, kind)?;
    items.sort_unstable_by(|a, b| b.enabled.cmp(&a.enabled).then(a.name.cmp(&b.name)));
    let mut menu = Menu {
        enabled: Vec::new(),
        disabled: Vec::new(),
        tokens: Vec::new(),
    };
    let active = items.partition_point(|item| item.enabled);
    menu.enabled.try_reserve_exact(active)?;
    menu.disabled.try_reserve_exact(items.len() - active)?;
    menu.tokens.try_reserve_exact(items.len())?;
    for item in items {
        menu.tokens.push(item.token()?);
        let group = if item.enabled {
            &mut menu.enabled
        } else {
            &mut menu.disabled
        };
        group.push(item.name);
    }
    Ok(menu)
}

fn selected(entries: &mut Vec<Item>, name: &str, token: &str) -> io::Result<Item> {
    let index = entries
        .iter()
        .position(|i| i.name == name)
        .ok_or_else(changed)?;
    let item = entries.swap_remove(index);
    item.check(token)?;
    Ok(item)
}

fn retire(item: &Item, stage: PathBuf, lock: &File) -> io::Result<()> {
    REVISION.fetch_add(1, Ordering::Release);
    let cleanup = || -> io::Result<()> {
        if !stage.symlink_metadata()?.is_dir() {
            return Err(changed());
        }
        for file in item.files() {
            fs::remove_file(stage.join(file.file_name().ok_or_else(changed)?))?;
        }
        fs::remove_dir(&stage)
    };
    let result = cleanup();
    let _ = lock.sync_all();
    result.map_err(|_| {
        Error::other("Change applied. Couldn’t clear all the old files from local storage.")
    })
}

pub fn remove(root: &Path, kind: Kind, name: &str, token: &str) -> io::Result<()> {
    let dir = directory(root, kind, false)?;
    let lock = lock(&dir)?;
    let item = selected(&mut inventory(root, kind)?, name, token)?;
    let stage = tempfile::Builder::new()
        .prefix(".remove-")
        .tempdir_in(&dir)?;
    // Rename over an empty sibling so all members disappear together.
    fs::rename(item.folder()?, stage.path())?;
    retire(&item, stage.keep(), &lock)
}

pub fn replace(root: &Path, kind: Kind, name: &str, token: &str, source: &Path) -> io::Result<()> {
    let dir = directory(root, kind, false)?;
    let lock = lock(&dir)?;
    let mut entries = inventory(root, kind)?;
    let old = selected(&mut entries, name, token)?;
    let ext = extension(kind, source)?;
    if source.canonicalize()?.starts_with(dir.canonicalize()?) {
        return Err(Error::other(
            "Choose a replacement outside Sinopia’s installed copies.",
        ));
    }
    let stage = stage(&dir, kind, source, name, &ext, &entries, old.enabled)?;
    old.check(token)?;
    exchange(stage.path(), old.folder()?)?;
    retire(&old, stage.keep(), &lock)
}

#[cfg(target_os = "macos")]
use sinopia_appkit::settings::exchange;

// Non-Mac builds only compile this module for fixture tests.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    use nix::fcntl::{AT_FDCWD, RenameFlags, renameat2};
    renameat2(AT_FDCWD, a, AT_FDCWD, b, RenameFlags::RENAME_EXCHANGE)?;
    Ok(())
}

#[cfg(not(any(target_os = "macos", all(target_os = "linux", target_env = "gnu"))))]
fn exchange(_: &Path, _: &Path) -> io::Result<()> {
    Err(ErrorKind::Unsupported.into())
}
