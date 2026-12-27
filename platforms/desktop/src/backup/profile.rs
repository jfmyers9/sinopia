//! Archive names are relative to logical roots even on a Mac where both
//! roots are the same folder. Only include records Desktop knows how to
//! restore. In particular, never descend into resources, local rollback
//! directories, reader mount history or service accounts.
use sinopia_core::BookId;
use std::path::Path;

pub(super) fn allowed(relative: &Path) -> bool {
    matches!(classify(relative), Some(Kind::File))
}

pub(super) fn directory(relative: &Path) -> bool {
    matches!(classify(relative), Some(Kind::Directory))
}

enum Kind {
    Directory,
    File,
}

fn key(name: &str) -> bool {
    BookId::from_key(name).is_some()
}

fn book_record(name: &str, extensions: &[&str]) -> bool {
    name.split_once('.')
        .is_some_and(|(id, ext)| key(id) && extensions.contains(&ext))
}

fn source(name: &str) -> bool {
    // Deduplication markers for cumulative activity imported from readers.
    // The source key hashes a path. It carries no mount or account details.
    matches!(name.strip_prefix("reader-").and_then(|s| s.split_once('.')),
        Some((id, "x4-pro.source" | "kindle.source")) if key(id))
}

fn history(name: &str) -> bool {
    if matches!(name, "kindle.device" | "x4-pro.device") {
        return true;
    }
    name.strip_suffix(".session").is_some_and(|id| {
        (id.len() == 1 || !id.starts_with('0'))
            && id.bytes().all(|b| b.is_ascii_digit())
            && id.parse::<u64>().is_ok()
    })
}

fn classify(relative: &Path) -> Option<Kind> {
    use Kind::{Directory, File};
    // Compare raw archive components. Path::components would normalize
    // aliases such as "settings/./layout-v1" and repeated separators.
    let raw = relative.to_str()?;
    let mut parts = [""; 4];
    let mut len = 0;
    for part in raw.split('/') {
        *parts.get_mut(len)? = part;
        len += 1;
    }
    match &parts[..len] {
        ["state" | "settings"]
        | ["settings", "books"]
        | ["state", "progress" | "statistics" | "recovery-v1"]
        | ["state", "progress", "annotations" | "notebook-v1"] => Some(Directory),
        ["settings", "books", id] | ["state", "statistics" | "recovery-v1", id] if key(id) => {
            Some(Directory)
        }
        [
            "settings",
            "layout-v1" | "typography-v1" | "appearance-v1" | "library-v1" | "reopen-v1",
        ] => Some(File),
        ["settings", "books", id, "layout-v1" | "typography-v1"] if key(id) => Some(File),
        [
            "state",
            "library-collections-v1"
            | "library-recent-v1"
            | "library-continue-v1"
            | "library-favourites-v1"
            | "library-finished-v1"
            | "library-view-v1",
        ] => Some(File),
        ["state", name] if name.strip_prefix("library-folders-v1-").is_some_and(key) => Some(File),
        ["state", "progress", name] if name.strip_suffix(".position").is_some_and(key) => {
            Some(File)
        }
        ["state", "progress", "annotations", name] if book_record(name, &["marks", "bak"]) => {
            Some(File)
        }
        ["state", "progress", "notebook-v1", name] if book_record(name, &["notes", "pending"]) => {
            Some(File)
        }
        ["state", "recovery-v1", dir, name]
            if key(dir) && name.strip_suffix(".pending").is_some_and(key) =>
        {
            Some(File)
        }
        ["state", "statistics", name] if source(name) => Some(File),
        ["state", "statistics", id, name] if key(id) && history(name) => Some(File),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
