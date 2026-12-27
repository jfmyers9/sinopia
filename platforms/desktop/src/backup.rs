//! Offline profile archives. Only explicitly named local records can cross
//! this boundary. A CRC catches accidental damage, not malicious edits.
//! The worker holds at most two 32 KiB transfer blocks and bounded metadata.
//! Check cancellation between entries, chunks and individual file commits.
//! Blocking filesystem calls and one bounded sort can delay cancellation.
mod archive;
mod profile;
mod restore;
#[cfg(test)]
mod tests;

pub use archive::create;
pub use restore::{Plan, preview};
use std::{
    fs::{self, File},
    io::{self, ErrorKind::*},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

const MAX_ENTRIES: usize = 65_536;
const MAX_FILES: usize = 32_768;
const MAX_PATH: usize = 512;
const MAX_FILE: u64 = 128 << 20;
const MAX_TOTAL: u64 = 1 << 30;

#[derive(Clone, Debug)]
pub struct Roots {
    pub settings: PathBuf,
    pub state: PathBuf,
    pub progress: PathBuf,
    pub statistics: Option<PathBuf>,
    pub recovery: PathBuf,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub files: usize,
    pub bytes: u64,
    pub skipped: usize,
    pub excluded: usize,
    pub unsafe_paths: usize,
    pub conflicts: usize,
    pub identical: usize,
    pub contents: Contents,
}

/// Derived independently on write and read. The summary never exposes paths.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    pub positions: usize,
    pub notebooks: usize,
    pub marks: usize,
    pub history: usize,
    pub library: usize,
    pub preferences: usize,
}

impl Contents {
    fn include(&mut self, path: &Path) {
        let count = if path.starts_with("state/progress/notebook-v1") {
            &mut self.notebooks
        } else if path.starts_with("state/progress/annotations") {
            &mut self.marks
        } else if path.starts_with("state/progress") || path.starts_with("state/recovery-v1") {
            &mut self.positions
        } else if path.starts_with("state/statistics") {
            &mut self.history
        } else if path.starts_with("state") || path == Path::new("settings/library-v1") {
            &mut self.library
        } else {
            &mut self.preferences
        };
        *count += 1;
    }
}

fn check(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Interrupted.into());
    }
    Ok(())
}

fn validate(name: &str) -> io::Result<()> {
    if name.len() > MAX_PATH
        || name.contains(['\\', ':'])
        || name.chars().any(char::is_control)
        || name.split('/').any(|p| matches!(p, "" | "." | ".."))
        || !profile::allowed(Path::new(name))
    {
        return Err(InvalidData.into());
    }
    Ok(())
}

impl Roots {
    pub fn new(settings: PathBuf, state: PathBuf) -> Self {
        Self {
            settings,
            progress: state.join("progress"),
            statistics: Some(state.join("statistics")),
            recovery: state.join("recovery-v1"),
            state,
        }
    }

    // More specific prefixes win even when disabled or relocated. A flat
    // macOS profile is portable to split settings and state directories.
    fn slots(&self) -> [(&'static str, Option<&Path>); 5] {
        [
            ("state/progress", Some(&self.progress)),
            ("state/statistics", self.statistics.as_deref()),
            ("state/recovery-v1", Some(&self.recovery)),
            ("settings", Some(&self.settings)),
            ("state", Some(&self.state)),
        ]
    }

    fn path(&self, name: &str) -> io::Result<PathBuf> {
        for (prefix, root) in self.slots() {
            if let Ok(rest) = Path::new(name).strip_prefix(prefix) {
                return Ok(root.ok_or(Unsupported)?.join(rest));
            }
        }
        Err(InvalidData.into())
    }

    fn inventory(&self, cancel: &AtomicBool) -> io::Result<Inventory> {
        let mut result = Inventory::default();
        let slots = self.slots();
        for (i, (_, root)) in slots.iter().enumerate() {
            let Some(root) = *root else { continue };
            if slots[..i].iter().any(|(_, earlier)| *earlier == Some(root)) {
                continue;
            }
            directories(root, false)?;
            match root.symlink_metadata() {
                Ok(m) if m.is_dir() => result.visit(self, root, root, cancel)?,
                Err(e) if e.kind() == NotFound => continue,
                Err(e) => return Err(e),
                _ => return Err(InvalidData.into()),
            }
        }
        result.files.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(result)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    dev: u64,
    ino: u64,
    size: u64,
    modified: std::time::SystemTime,
}

impl Stamp {
    fn read(m: &fs::Metadata) -> io::Result<Self> {
        if !m.is_file() || m.nlink() != 1 {
            return Err(InvalidData.into());
        }
        Ok(Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.len(),
            modified: m.modified()?,
        })
    }

    fn verify(&self, path: &Path) -> io::Result<()> {
        if Self::read(&path.symlink_metadata()?)? != *self {
            return Err(InvalidData.into());
        }
        Ok(())
    }
}

fn open(path: &Path) -> io::Result<(File, Stamp)> {
    let stamp = Stamp::read(&path.symlink_metadata()?)?;
    let file = File::options()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    if Stamp::read(&file.metadata()?)? != stamp {
        return Err(InvalidData.into());
    }
    Ok((file, stamp))
}

#[derive(PartialEq, Eq)]
struct Record {
    name: String,
    stamp: Stamp,
}

#[derive(Default)]
struct Inventory {
    entries: usize,
    ambiguous: usize,
    files: Vec<Record>,
    summary: Summary,
}

impl Inventory {
    fn visit(
        &mut self,
        roots: &Roots,
        root: &Path,
        dir: &Path,
        cancel: &AtomicBool,
    ) -> io::Result<()> {
        check(cancel)?;
        if !dir.symlink_metadata()?.is_dir() {
            return Err(InvalidData.into());
        }
        for item in fs::read_dir(dir)? {
            check(cancel)?;
            self.entries += 1;
            if self.entries > MAX_ENTRIES {
                return Err(FileTooLarge.into());
            }
            let item = item?;
            let path = item.path();
            if roots.slots().iter().any(|(_, slot)| *slot == Some(&path)) {
                continue;
            }
            let meta = item.metadata()?;
            let suffix = path.strip_prefix(root).map_err(|_| InvalidData)?;
            let mut candidates = roots
                .slots()
                .into_iter()
                .filter(|(_, slot)| *slot == Some(root))
                .map(|(key, _)| Path::new(key).join(suffix));
            let safe = meta.is_dir() || meta.is_file() && meta.nlink() == 1;
            if !safe {
                // Even when an archive contains no pending file, an unsafe
                // destination pending file can affect the restored notebook.
                if candidates.any(|n| profile::allowed(&n) || profile::directory(&n)) {
                    self.ambiguous += 1;
                }
                self.summary.skipped += 1;
                self.summary.unsafe_paths += 1;
                continue;
            }
            let allowed = candidates.find(|name| {
                let Some(s) = name.to_str() else { return false };
                s.len() <= MAX_PATH
                    && (if meta.is_dir() {
                        profile::directory(name)
                    } else {
                        validate(s).is_ok()
                    })
                    && roots.path(s).is_ok_and(|p| p == path)
            });
            let Some(name) = allowed else {
                self.summary.excluded += 1;
                self.summary.skipped += 1;
                continue;
            };
            if meta.is_dir() {
                if suffix.components().count() > 10 {
                    return Err(InvalidData.into());
                }
                self.visit(roots, root, &path, cancel)?;
            } else {
                if self.files.len() >= MAX_FILES
                    || meta.len() > MAX_FILE
                    || self.summary.bytes + meta.len() > MAX_TOTAL
                {
                    return Err(FileTooLarge.into());
                }
                self.summary.files += 1;
                self.summary.contents.include(&name);
                self.summary.bytes += meta.len();
                self.files.try_reserve(1).map_err(|_| OutOfMemory)?;
                self.files.push(Record {
                    name: name
                        .into_os_string()
                        .into_string()
                        .map_err(|_| InvalidData)?,
                    stamp: Stamp::read(&meta)?,
                });
            }
        }
        Ok(())
    }
}

// Check each ancestor before descending. macOS has system-managed /var
// and /tmp aliases, including for temporary profiles created by AppKit.
fn directories(path: &Path, create: bool) -> io::Result<()> {
    let mut parent = PathBuf::new();
    for part in std::path::absolute(path)?.components() {
        if part == std::path::Component::ParentDir {
            return Err(InvalidInput.into());
        }
        parent.push(part);
        #[cfg(target_os = "macos")]
        if matches!(parent.to_str(), Some("/var" | "/tmp")) {
            continue;
        }
        match parent.symlink_metadata() {
            Ok(m) if m.is_dir() => (),
            Err(e) if e.kind() == NotFound => {
                if create {
                    fs::create_dir(&parent)?
                } else {
                    return Ok(());
                }
            }
            Err(e) => return Err(e),
            _ => return Err(InvalidData.into()),
        }
    }
    Ok(())
}
