use sinopia_core::BookId;
use std::path::Path;

/// Lines shown under Book statistics. The caller adds Back.
pub(super) fn lines(_root: &Path, _book: BookId) -> Vec<String> {
    vec!["No saved totals".into()]
}
