//! Snapshot the local EPUB save on selection. This screen neither opens
//! the book to validate an anchor nor performs a sync or a repair.
use sinopia_core::BookId;
use sinopia_storage::{fat, record};
use std::path::Path;

pub(super) fn lines(root: &Path, book: BookId) -> Vec<String> {
    let path = root.join(format!("{book}.position"));
    let mut rows = vec!["Book ID".into(), book.to_string()];
    // Read at most 65 bytes each from the primary and its FAT backup.
    // A staged .new file is never a published position.
    match fat::load(&path, record::decode) {
        Ok(Some(position)) => {
            if let Some(chapter) = position.chapter {
                rows.push("Chapter (zero-based)".into());
                rows.push(chapter.to_string());
                rows.push("Normalized byte".into());
                rows.push(position.byte_offset.to_string());
            } else {
                rows.push("Invalid EPUB save".into());
            }
        }
        Ok(None) => {
            let status = match (path.try_exists(), path.with_extension("bak").try_exists()) {
                (Ok(false), Ok(false)) => "No saved position",
                (Ok(_), Ok(_)) => "Damaged save",
                _ => "Save unavailable",
            };
            rows.push(status.into());
        }
        Err(_) => rows.push("Save unavailable".into()),
    }
    rows
}
