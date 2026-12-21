//! A bounded MRU list. Only a freshly opened reader supplies a progress key.
//! Text has no ID at discovery time, so a file stamp is a sorting hint only.
use sinopia_core::BookId;
use sinopia_storage::library::{Availability, Book};
use std::{
    collections::HashMap,
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const LIMIT: usize = 64;

pub fn directory() -> Option<PathBuf> {
    let configured = |name| {
        env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(path) =
        configured("SINOPIA_PROGRESS_DIR").or_else(|| configured("RUSTLE_PROGRESS_DIR"))
    {
        return Some(path);
    }
    if let Some(root) = configured("XDG_STATE_HOME").filter(|p| p.is_absolute()) {
        return Some(root.join("sinopia"));
    }
    Some(env::home_dir()?.join(if cfg!(target_os = "macos") {
        "Library/Application Support/Sinopia"
    } else {
        ".local/state/sinopia"
    }))
}

fn stamp(path: &Path) -> Option<String> {
    let file = fs::metadata(path).ok()?;
    let time = file
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    #[cfg(unix)]
    let key = {
        use std::os::unix::fs::MetadataExt;
        format!("{}-{}", file.dev(), file.ino())
    };
    #[cfg(not(unix))]
    let key = String::new();
    Some(format!("{key}-{}-{time}", file.len()))
}

pub struct Recent {
    directory: Option<PathBuf>,
    entries: Vec<(String, String)>,
    stamps: HashMap<PathBuf, String>,
    pending: HashMap<PathBuf, String>,
}

const NAME: &str = "library-recent-v1";

impl Recent {
    pub fn load(directory: Option<PathBuf>) -> Self {
        let mut data = String::new();
        if let Some(dir) = &directory
            && let Ok(file) = fs::File::open(dir.join(NAME))
        {
            let _ = file.take(8192).read_to_string(&mut data);
        }
        let entries = data
            .lines()
            .filter_map(|line| {
                let (id, hint) = line.split_once(' ')?;
                (id.len() == 16 && id.bytes().all(|c| c.is_ascii_hexdigit()) && hint.len() <= 100)
                    .then(|| (id.to_owned(), hint.to_owned()))
            })
            .take(LIMIT)
            .collect();
        Self {
            directory,
            entries,
            stamps: HashMap::new(),
            pending: HashMap::new(),
        }
    }

    pub fn cancel_scan(&mut self) {
        self.pending.clear();
    }

    pub fn commit_scan(&mut self) {
        self.stamps = std::mem::take(&mut self.pending);
    }

    // Gather text metadata alongside each batch. Sorting and rendering
    // must never stat an entire folder in response to a key press.
    pub fn observe(&mut self, books: &[Book<PathBuf>]) {
        if !self.entries.iter().any(|(_, hint)| !hint.is_empty()) {
            return;
        }
        for book in books {
            if book.availability == Availability::Unchecked {
                let path = &book.locations[0];
                if !self.pending.contains_key(path) {
                    self.pending
                        .insert(path.clone(), stamp(path).unwrap_or_default());
                }
            }
        }
    }

    pub fn rank(&self, book: &Book<PathBuf>) -> Option<usize> {
        if let Some(id) = book.id {
            let id = id.to_string();
            return self.entries.iter().position(|(key, _)| *key == id);
        }
        let hint = self
            .stamps
            .get(&book.locations[0])
            .filter(|v| !v.is_empty())?;
        self.entries.iter().position(|(_, saved)| saved == hint)
    }

    pub fn opened(&mut self, id: BookId, text: Option<&Path>) -> io::Result<()> {
        let id = id.to_string();
        let hint = text.and_then(stamp).unwrap_or_default();
        if let Some(path) = text {
            self.stamps.insert(path.to_owned(), hint.clone());
        }
        self.entries.retain(|(key, _)| *key != id);
        self.entries.insert(0, (id, hint));
        self.entries.truncate(LIMIT);
        let Some(dir) = &self.directory else {
            return Ok(());
        };
        fs::create_dir_all(dir)?;
        let path = dir.join(NAME);
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&temp)?;
        let result = self
            .entries
            .iter()
            .try_for_each(|(id, hint)| writeln!(file, "{id} {hint}"));
        drop(file);
        let result = result.and_then(|()| fs::rename(&temp, path));
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}
