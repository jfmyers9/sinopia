use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const LIBRARY_FILE: &str = "library-v1";
const MAX_LIBRARY_PATH: usize = 8192;

pub fn load_library_dir(settings_dir: &Path) -> Option<PathBuf> {
    let mut record = String::new();
    fs::File::open(settings_dir.join(LIBRARY_FILE))
        .ok()?
        .take(MAX_LIBRARY_PATH as u64 + 1)
        .read_to_string(&mut record)
        .ok()?;
    if record.len() > MAX_LIBRARY_PATH {
        return None;
    }
    let trimmed = record.strip_suffix('\n').unwrap_or(&record);
    let trimmed = trimmed.strip_suffix('\r').unwrap_or(trimmed);
    if trimmed.is_empty() || trimmed.bytes().any(|b| matches!(b, b'\0' | b'\n' | b'\r')) {
        return None;
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() || !path.is_dir() {
        return None;
    }
    Some(path)
}

pub fn save_library_dir(settings_dir: &Path, library: &Path) -> io::Result<()> {
    if !library.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "library path must be absolute",
        ));
    }
    let raw = library
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid library path"))?;
    if raw.is_empty()
        || raw.len() > MAX_LIBRARY_PATH
        || raw.bytes().any(|b| matches!(b, b'\0' | b'\n' | b'\r'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid library path",
        ));
    }
    fs::create_dir_all(settings_dir)?;
    let staged = settings_dir.join(format!(".{LIBRARY_FILE}-{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&staged)?;
    let result = (|| {
        file.write_all(raw.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&staged, settings_dir.join(LIBRARY_FILE))
    })();
    if result.is_err() {
        let _ = fs::remove_file(staged);
    }
    result
}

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

pub fn stamp(path: &Path) -> Option<String> {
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

pub fn save_records<'a>(
    dir: &Path,
    name: &str,
    records: impl IntoIterator<Item = (&'a String, &'a String)>,
) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join(name);
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&temp)?;
    let result = records
        .into_iter()
        .try_for_each(|(id, hint)| writeln!(file, "{id} {hint}"));
    drop(file);
    let result = result.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_dir(label: &str) -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = env::temp_dir().join(format!(
            "sinopia-library-state-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn library_dir_roundtrip_and_rejection() {
        let root = temp_dir("roundtrip");
        let settings = root.join("settings");
        let books = root.join("My Books 東京");
        fs::create_dir(&books).unwrap();

        // Missing file -> None.
        assert_eq!(load_library_dir(&settings), None);

        // Save and load roundtrip.
        save_library_dir(&settings, &books).unwrap();
        assert_eq!(load_library_dir(&settings), Some(books.clone()));

        // Trailing newline in hand-edited file is accepted.
        fs::write(
            settings.join(LIBRARY_FILE),
            format!("{}\r\n", books.display()),
        )
        .unwrap();
        assert_eq!(load_library_dir(&settings), Some(books.clone()));

        // Relative path rejected on both save and load.
        assert!(save_library_dir(&settings, Path::new("relative/books")).is_err());
        fs::write(settings.join(LIBRARY_FILE), "relative/books").unwrap();
        assert_eq!(load_library_dir(&settings), None);

        // Empty, multiline, NUL, and oversized records are rejected.
        for bad in [
            "".to_owned(),
            "\n".to_owned(),
            format!("{}\n{}", books.display(), books.display()),
            format!("{}\0extra", books.display()),
            format!("/{}", "a".repeat(MAX_LIBRARY_PATH + 10)),
        ] {
            fs::write(settings.join(LIBRARY_FILE), &bad).unwrap();
            assert_eq!(load_library_dir(&settings), None, "accepted {bad:?}");
        }
        assert!(
            save_library_dir(
                &settings,
                Path::new(&format!("/{}", "a".repeat(MAX_LIBRARY_PATH)))
            )
            .is_err()
        );
        assert!(save_library_dir(&settings, Path::new("/tmp/a\nb")).is_err());

        // File instead of directory, or deleted directory -> None.
        let regular_file = root.join("not-a-dir.txt");
        fs::write(&regular_file, b"hello").unwrap();
        save_library_dir(&settings, &regular_file).unwrap();
        assert_eq!(load_library_dir(&settings), None);

        save_library_dir(&settings, &books).unwrap();
        assert_eq!(load_library_dir(&settings), Some(books.clone()));
        fs::remove_dir(&books).unwrap();
        assert_eq!(load_library_dir(&settings), None);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn library_dir_atomic_write_preserves_prior_value_on_error() {
        let root = temp_dir("atomic");
        let settings = root.join("settings");
        let first = root.join("first");
        let second = root.join("second");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();

        save_library_dir(&settings, &first).unwrap();
        assert_eq!(load_library_dir(&settings), Some(first.clone()));

        // Block staging file creation with a directory.
        let blocked = settings.join(format!(".{LIBRARY_FILE}-{}.tmp", std::process::id()));
        fs::create_dir(&blocked).unwrap();
        assert!(save_library_dir(&settings, &second).is_err());
        assert_eq!(load_library_dir(&settings), Some(first));

        fs::remove_dir(blocked).unwrap();
        save_library_dir(&settings, &second).unwrap();
        assert_eq!(load_library_dir(&settings), Some(second));

        fs::remove_dir_all(root).unwrap();
    }
}
