//! macOS restores the document, never a snapshot of its page. The normal
//! reader still resolves the latest local anchor, recovery and handoff.
use sinopia_core::BookId;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const FILE: &str = "reopen-v1";
const ENABLED: &str = "enabled\n";
const MAX_RECORD: usize = 8192;

fn read(settings: Option<&Path>) -> Option<String> {
    let path = settings?.join(FILE);
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    let mut value = String::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_RECORD as u64 + 1)
        .read_to_string(&mut value)
        .ok()?;
    (value.len() <= MAX_RECORD && value.starts_with(ENABLED)).then_some(value)
}

pub(crate) fn enabled(settings: Option<&Path>) -> bool {
    read(settings).is_some()
}

fn write(dir: &Path, value: &str) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(value.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(dir.join(FILE))?;
    Ok(())
}

pub(crate) fn set_enabled(settings: Option<&Path>, value: bool) -> io::Result<()> {
    let dir = settings.ok_or_else(|| io::Error::other("Settings folder unavailable"))?;
    if value {
        if !enabled(settings) {
            write(dir, ENABLED)?;
        }
    } else if let Err(error) = fs::remove_file(dir.join(FILE))
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(error);
    }
    Ok(())
}

fn valid(path: &str) -> bool {
    Path::new(path).is_absolute() && !path.contains(['\0', '\r', '\n'])
}

/// Called on document transitions only. Back clears the target, while
/// disabling removes both the preference and the last path.
pub(crate) fn record(settings: Option<&Path>, book: Option<(&Path, BookId)>) -> io::Result<()> {
    let Some((dir, previous)) = settings.zip(read(settings)) else {
        return Ok(());
    };
    let mut value = ENABLED.to_owned();
    if let Some((path, id)) = book
        && let Ok(path) = std::path::absolute(path)
        && let Some(raw) = path.to_str()
        && valid(raw)
        && super::is_supported_book(&path)
    {
        let candidate = format!("{ENABLED}{id}\n{raw}");
        if candidate.len() <= MAX_RECORD {
            value = candidate;
        }
    }
    if value != previous {
        write(dir, &value)?;
    }
    Ok(())
}

pub(super) fn last(settings: Option<&Path>) -> Option<(PathBuf, BookId)> {
    let value = read(settings)?;
    let (key, path) = value.strip_prefix(ENABLED)?.split_once('\n')?;
    let id = BookId::from_key(key)?;
    valid(path).then(|| (PathBuf::from(path), id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_never_keeps_a_path_or_creates_a_settings_folder() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings");
        let book = dir.path().join("story.txt");
        fs::write(&book, "test").unwrap();
        let target = Some((book.as_path(), BookId::for_text("test")));
        record(Some(&settings), target).unwrap();
        assert!(!settings.exists());
        set_enabled(Some(&settings), true).unwrap();
        record(Some(&settings), target).unwrap();
        assert_eq!(
            last(Some(&settings)),
            Some((book, BookId::for_text("test")))
        );
        set_enabled(Some(&settings), false).unwrap();
        assert!(!settings.join(FILE).exists());
    }

    #[test]
    fn restoration_rejects_malformed_and_oversize_records() {
        let dir = tempfile::tempdir().unwrap();
        let id = BookId::for_text("test");
        for record in [
            format!("disabled\n{id}\n/file.txt"),
            format!("{ENABLED}invalid\n/file.txt"),
            format!("{ENABLED}{id}\nrelative.txt"),
            format!("{ENABLED}{id}\n/extra\nfile.txt"),
            format!("{ENABLED}{id}\n/{}file.txt", "x".repeat(MAX_RECORD)),
        ] {
            fs::write(dir.path().join(FILE), record).unwrap();
            assert_eq!(last(Some(dir.path())), None);
        }
        assert!(set_enabled(None, true).is_err());
        assert!(!enabled(None));
    }
}
