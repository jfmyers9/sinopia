//! Snapshot the local EPUB save on selection. This screen neither opens
//! the book to validate an anchor nor performs a sync or a repair.
use sinopia_core::{BookId, ProgressStore};
use sinopia_storage::FileProgressStore;
use std::path::Path;

pub(super) fn lines(root: &Path, book: BookId, fat: bool) -> Vec<String> {
    let store = if fat {
        FileProgressStore::on_fat(root)
    } else {
        FileProgressStore::new(root)
    };
    let mut rows = vec!["Book ID".into(), book.to_string()];
    // Read at most 65 bytes each from the primary and its FAT backup.
    // A staged .new file is never a published position.
    match store.load(book) {
        Ok(Some(position)) => {
            if let Some(chapter) = position.chapter {
                rows.push("Chapter (zero-based)".into());
                rows.push(chapter.to_string());
                rows.push("Normalized byte".into());
                let mut byte = position.byte_offset.to_string();
                // The list fits 18 decimal digits in both bundled faces.
                // Wrap extreme stored values without rounding the offset.
                if byte.len() > 18 {
                    let tail = byte.split_off(10);
                    rows.push(byte);
                    rows.push(tail);
                } else {
                    rows.push(byte);
                }
            } else {
                rows.push("Invalid EPUB save".into());
            }
        }
        Ok(None) => {
            let path = root.join(format!("{book}.position"));
            let present = match path.try_exists() {
                Ok(false) if fat => path.with_extension("bak").try_exists(),
                other => other,
            };
            let status = match present {
                Ok(false) => "No saved position",
                Ok(true) => "Damaged save",
                Err(_) => "Save unavailable",
            };
            rows.push(status.into());
        }
        Err(_) => rows.push("Save unavailable".into()),
    }
    rows
}
