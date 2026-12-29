//! Private copies owned by Sinopia's Settings. Each active or disabled
//! resource is one complete directory. A single rename publishes a set.
mod maintenance;
#[cfg(test)]
mod tests;
mod validate;

#[cfg(target_os = "macos")]
pub use maintenance::Menu;
pub use maintenance::{menu, remove, replace};

use std::{
    fs::{self, File},
    io::{self, Error, ErrorKind},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const DIR: &str = "resources-v1";
const MAX_DIRECTORY_ENTRIES: usize = 128;
const FONT_BYTES: u64 = 32 << 20;
// Capture the exact component list for inventory, staging and retirement.
// Retirement runs after the old directory has been renamed out of view.
fn components(path: &Path) -> io::Result<Vec<(&'static str, u64)>> {
    let present = |ext: &str| match path.with_extension(ext).symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    };
    let data = match (present("dict")?, present("dict.dz")?) {
        (true, true) => {
            return Err(Error::other(
                "Choose either .dict or .dict.dz for this dictionary.",
            ));
        }
        (false, true) => "dict.dz",
        _ => "dict",
    };
    let mut parts = vec![("ifo", 8192), ("idx", 8 << 20), (data, 128 << 20)];
    if present("syn")? {
        parts.push(("syn", 8 << 20));
    }
    Ok(parts)
}
static REVISION: AtomicU64 = AtomicU64::new(0);

pub fn revision() -> u64 {
    REVISION.load(Ordering::Acquire)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Font,
    Dictionary,
}

impl Kind {
    fn directory(self) -> &'static str {
        match self {
            Self::Font => "fonts",
            Self::Dictionary => "dictionaries",
        }
    }

    fn check_capacity(self, entries: &[Item], additional: Option<u64>) -> io::Result<()> {
        self.capacity(entries, additional, true)
    }

    fn capacity(self, entries: &[Item], additional: Option<u64>, active: bool) -> io::Result<()> {
        let (count, total) = match self {
            Self::Font => (32, 256 << 20),
            Self::Dictionary => (8, 512 << 20),
        };
        if let Some(bytes) = additional
            && (entries.len() >= 2 * count
                || entries.iter().map(|i| i.bytes).sum::<u64>() + bytes > total)
        {
            return Err(Error::other(
                "Storage is full. Remove an installed copy, including disabled items, to free space.",
            ));
        }
        if !active {
            return Ok(());
        }
        let configured = if self == Self::Dictionary {
            crate::progress::configured_dictionaries().len()
        } else {
            0
        };
        if entries.iter().filter(|i| i.enabled).count() + configured >= count {
            return Err(Error::other(match self {
                Self::Font => "32 fonts are active. Disable one before adding another.",
                Self::Dictionary => {
                    "Eight dictionaries are active, including any configured at launch. Disable one first."
                }
            }));
        }
        Ok(())
    }
}

struct Item {
    name: String,
    path: PathBuf,
    enabled: bool,
    bytes: u64,
    siblings: Vec<PathBuf>,
}

fn valid(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 96
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':'])
        && !name.contains(char::is_control)
}

fn regular_size(path: &Path, limit: u64) -> io::Result<u64> {
    let info = path.symlink_metadata()?;
    if !info.is_file() || !(1..=limit).contains(&info.len()) {
        return Err(Error::other(format!(
            "Select a regular, nonempty .{} file up to {limit} bytes.",
            path.extension().unwrap_or_default().to_string_lossy()
        )));
    }
    Ok(info.len())
}

fn inspect(kind: Kind, dir: &Path, name: &str, enabled: bool) -> io::Result<Item> {
    let mut siblings = Vec::new();
    let (path, bytes) = match kind {
        Kind::Font => {
            let mut path = dir.join(format!("{name}.ttf"));
            if !path.try_exists()? {
                path.set_extension("otf");
            }
            let len = regular_size(&path, FONT_BYTES)?;
            (path, len)
        }
        Kind::Dictionary => {
            let path = dir.join(format!("{name}.ifo"));
            let mut bytes = 0;
            for (ext, limit) in components(&path)? {
                let part = path.with_extension(ext);
                bytes += regular_size(&part, limit)?;
                if ext != "ifo" {
                    siblings.push(part);
                }
            }
            (path, bytes)
        }
    };
    Ok(Item {
        name: name.to_owned(),
        path,
        enabled,
        bytes,
        siblings,
    })
}

fn directory(root: &Path, kind: Kind, create: bool) -> io::Result<PathBuf> {
    if create {
        fs::create_dir_all(root)?;
    }
    let mut path = root.to_owned();
    for part in ["", DIR, kind.directory()] {
        if !part.is_empty() {
            path.push(part);
        }
        if create
            && let Err(e) = fs::create_dir(&path)
            && e.kind() != ErrorKind::AlreadyExists
        {
            return Err(e);
        }
        if !path.symlink_metadata()?.is_dir() {
            return Err(Error::other(
                "Expected a local settings folder without symbolic links.",
            ));
        }
    }
    Ok(path)
}

fn inventory(root: &Path, kind: Kind) -> io::Result<Vec<Item>> {
    let dir = match directory(root, kind, false) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        other => other?,
    };
    let mut entries = Vec::new();
    for (n, entry) in fs::read_dir(dir)?.enumerate() {
        if n == MAX_DIRECTORY_ENTRIES {
            return Err(Error::other("Too many items in the resource folder."));
        }
        let entry = entry?;
        let key = entry.file_name();
        if let Some((name, state)) = key.to_str().and_then(|s| s.rsplit_once('.'))
            && matches!(state, "on" | "off")
            && valid(name)
            && entry.file_type()?.is_dir()
            && let Ok(item) = inspect(kind, &entry.path(), name, state == "on")
        {
            entries.try_reserve(1).map_err(|_| ErrorKind::OutOfMemory)?;
            entries.push(item);
        }
    }
    entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

#[cfg(test)]
pub fn list(root: &Path, kind: Kind) -> io::Result<Vec<String>> {
    Ok(inventory(root, kind)?
        .into_iter()
        .filter(|i| i.enabled)
        .map(|i| i.name)
        .collect())
}

#[cfg(test)]
pub fn disabled(root: &Path, kind: Kind) -> io::Result<Vec<String>> {
    Ok(inventory(root, kind)?
        .into_iter()
        .filter(|i| !i.enabled)
        .map(|i| i.name)
        .collect())
}

pub fn paths(root: &Path, kind: Kind) -> Vec<PathBuf> {
    inventory(root, kind)
        .unwrap_or_default()
        .into_iter()
        .filter(|i| i.enabled)
        .map(|i| i.path)
        .collect()
}

fn lock(dir: &Path) -> io::Result<File> {
    #[cfg(unix)]
    let file = File::open(dir)?;
    #[cfg(not(unix))]
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(".lock"))?;
    file.try_lock()?;
    Ok(file)
}

fn publish(from: &Path, to: &Path, lock: &File) -> io::Result<()> {
    match to.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
        Ok(_) => return Err(Error::other("That name is already installed.")),
    }
    fs::rename(from, to)?;
    let _ = lock.sync_all();
    REVISION.fetch_add(1, Ordering::Release);
    Ok(())
}

fn extension(kind: Kind, source: &Path) -> io::Result<String> {
    let ext = source
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    match kind {
        Kind::Font if !matches!(ext.as_str(), "ttf" | "otf") => {
            return Err(Error::other("Choose a .ttf or .otf font."));
        }
        Kind::Dictionary if ext != "ifo" => {
            return Err(Error::other(
                "Choose the .ifo beside its .idx and .dict files.",
            ));
        }
        _ => {}
    }
    Ok(ext)
}

pub fn install(root: &Path, kind: Kind, source: &Path) -> io::Result<String> {
    let Some(name) = source
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| valid(s))
    else {
        return Err(Error::other(
            "Use a visible filename with a name of up to 96 UTF-8 bytes.",
        ));
    };
    let ext = extension(kind, source)?;
    let dir = directory(root, kind, true)?;
    let lock = lock(&dir)?;
    let entries = inventory(root, kind)?;
    if let Some(item) = entries.iter().find(|i| i.name.eq_ignore_ascii_case(name)) {
        return Err(Error::other(if item.enabled {
            "This name is already installed."
        } else {
            "Already installed. Enable it in Settings."
        }));
    }
    if dir.join(format!("{name}.off")).try_exists()? {
        return Err(Error::other("A disabled copy already uses this name."));
    }
    kind.check_capacity(&entries, Some(0))?;
    let stage = stage(&dir, kind, source, name, &ext, &entries, true)?;
    publish(stage.path(), &dir.join(format!("{name}.on")), &lock)?;
    Ok(name.to_owned())
}

fn stage(
    dir: &Path,
    kind: Kind,
    source: &Path,
    name: &str,
    ext: &str,
    entries: &[Item],
    active: bool,
) -> io::Result<tempfile::TempDir> {
    let stage = tempfile::Builder::new()
        .prefix(".install-")
        .tempdir_in(dir)?;
    let target = stage.path().join(format!("{name}.{ext}"));
    match kind {
        Kind::Font => validate::copy(source, &target, FONT_BYTES)?,
        Kind::Dictionary => {
            for (ext, limit) in components(source)? {
                let src = if ext == "ifo" {
                    source.to_owned()
                } else {
                    source.with_extension(ext)
                };
                validate::copy(&src, &target.with_extension(ext), limit)
                    .map_err(|e| Error::new(e.kind(), format!("Cannot copy .{ext}. {e}")))?;
            }
        }
    }
    let item = inspect(kind, stage.path(), name, true)?;
    kind.capacity(entries, Some(item.bytes), active)?;
    validate::check(kind, &item.path)?;
    #[cfg(unix)]
    File::open(stage.path())?.sync_all()?;
    Ok(stage)
}

fn set(root: &Path, kind: Kind, name: &str, enabled: bool) -> io::Result<()> {
    let dir = directory(root, kind, false)?;
    let lock = lock(&dir)?;
    let entries = inventory(root, kind)?;
    let item = entries
        .iter()
        .find(|i| i.name == name && i.enabled != enabled)
        .ok_or_else(|| Error::other("The resource list changed. Reopen Settings."))?;
    if enabled {
        kind.check_capacity(&entries, None)?;
        validate::check(kind, &item.path)?;
    }
    let suffix = if enabled { "on" } else { "off" };
    publish(
        item.path.parent().ok_or(ErrorKind::InvalidInput)?,
        &dir.join(format!("{name}.{suffix}")),
        &lock,
    )
}

pub fn disable(root: &Path, kind: Kind, name: &str) -> io::Result<()> {
    set(root, kind, name, false)
}

pub fn enable(root: &Path, kind: Kind, name: &str) -> io::Result<()> {
    set(root, kind, name, true)
}
