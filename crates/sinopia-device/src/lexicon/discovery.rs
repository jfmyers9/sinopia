//! Discover named sets lazily, once per unchanged directory tree.
//! No scan during page turns. A visit probes the four legacy names
//! and at most nine directory stamps. A rescan reads up to 128 entries
//! total at depth <= 2. The chosen path stays fixed until dismissal.
use super::{INFO_FILES, SlotSelection, Stamp, metadata};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const SLOTS: usize = SlotSelection::CAPACITY;
const FOLDERS: usize = 8;
const ENTRIES: usize = 128;

#[derive(Default)]
pub(super) struct Catalog {
    legacy: [bool; SLOTS],
    directories: Vec<(PathBuf, Stamp)>,
    candidates: Vec<PathBuf>,
}

impl Catalog {
    pub fn probe(&mut self, root: &Path) -> io::Result<SlotSelection> {
        let mut failure = None;
        for (used, file) in self.legacy.iter_mut().zip(INFO_FILES) {
            *used = match metadata(&root.join(file)) {
                Ok(_) => true,
                Err(e) => {
                    if e.kind() != io::ErrorKind::NotFound {
                        failure = Some(e);
                    }
                    false
                }
            };
        }
        if !self.legacy.iter().all(|&used| used) && !self.current() {
            self.candidates.clear();
            self.directories.clear();
            let dir = root.join("Dictionaries");
            match metadata(&dir) {
                Ok(info) if info.is_dir() => {
                    let mut budget = ENTRIES;
                    if let Err(e) = self.scan(dir, info, &mut budget, true) {
                        self.directories.clear();
                        failure = Some(e);
                    }
                }
                Err(e) if e.kind() != io::ErrorKind::NotFound => failure = Some(e),
                _ => {}
            }
        }
        let selection =
            SlotSelection::probe(|slot| self.legacy[slot] || self.named(slot).is_some());
        if selection == SlotSelection::Missing
            && let Some(e) = failure
        {
            return Err(e);
        }
        Ok(selection)
    }

    fn current(&self) -> bool {
        !self.directories.is_empty()
            && self.directories.iter().all(|(path, stamp)| {
                stamp.modified.is_some()
                    && metadata(path).is_ok_and(|info| info.is_dir() && *stamp == Stamp::new(&info))
            })
    }

    fn scan(
        &mut self,
        path: PathBuf,
        info: fs::Metadata,
        left: &mut usize,
        descend: bool,
    ) -> io::Result<()> {
        let mut dir = fs::read_dir(&path)?;
        self.directories
            .try_reserve(1)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        self.directories.push((path, Stamp::new(&info)));
        while *left > 0 {
            let Some(item) = dir.next() else {
                break;
            };
            *left -= 1;
            let entry = item?;
            let name = entry.file_name();
            if name
                .to_str()
                .is_none_or(|s| s.starts_with('.') || s.chars().any(char::is_control))
            {
                continue;
            }
            let path = entry.path();
            let info = metadata(&path)?;
            if info.is_dir() && descend && self.directories.len() <= FOLDERS {
                self.scan(path, info, left, false)?;
            } else if info.is_file() && path.extension().is_some_and(|ext| ext == "ifo") {
                // Keep only the lexicographically first four candidates.
                let i = self.candidates.partition_point(|p| p < &path);
                if i < SLOTS {
                    if self.candidates.len() == SLOTS {
                        self.candidates.pop();
                    }
                    self.candidates
                        .try_reserve(1)
                        .map_err(|_| io::ErrorKind::OutOfMemory)?;
                    self.candidates.insert(i, path);
                }
            }
        }
        Ok(())
    }

    pub fn named(&self, slot: usize) -> Option<&Path> {
        if *self.legacy.get(slot)? {
            return None;
        }
        let ordinal = self.legacy[..slot].iter().filter(|&&used| !used).count();
        self.candidates.get(ordinal).map(PathBuf::as_path)
    }

    pub fn path(&self, root: &Path, slot: usize) -> io::Result<PathBuf> {
        if let Some(path) = self.named(slot) {
            // Recheck parents while resolving a frozen picker. Do not follow
            // a replacement symlink on hosts where those are possible.
            let folder = root.join("Dictionaries");
            let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
            if !metadata(&folder)?.is_dir() || (parent != folder && !metadata(parent)?.is_dir()) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            return Ok(path.to_owned());
        }
        Ok(root.join(INFO_FILES.get(slot).ok_or(io::ErrorKind::InvalidInput)?))
    }

    pub fn labels(&self) -> [&str; SLOTS] {
        let mut labels = [
            "Dictionary 1",
            "Dictionary 2",
            "Dictionary 3",
            "Dictionary 4",
        ];
        for (i, label) in labels.iter_mut().enumerate() {
            if let Some(path) = self.named(i) {
                let folder = path
                    .parent()
                    .and_then(Path::file_name)
                    .and_then(|s| s.to_str());
                if let Some(name) = folder
                    .filter(|s| *s != "Dictionaries")
                    .or_else(|| path.file_stem()?.to_str())
                {
                    *label = name;
                }
            }
        }
        labels
    }
}
