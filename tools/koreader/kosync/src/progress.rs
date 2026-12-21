//! Host-only whole-book progress in normalized EPUB text.
use sinopia_core::{EpubError, Publication, ReadingPosition};

#[derive(Debug, PartialEq, Eq)]
pub enum ProgressError {
    InvalidPosition,
    EmptyBook,
    Publication(EpubError),
}

/// Fraction of normalized Unicode scalar values strictly before this anchor.
///
/// Includes all whitespace emitted by Sinopia, including chapter-final newlines.
/// Empty linear spine items retain their chapter indices but contribute no text.
/// The anchor must point at a scalar start, so the first position is 0 and the
/// last is below 1. Completion is a separate event.
///
/// Scans the publication once, holding at most one collected section. A read
/// error anywhere, even after the anchor, invalidates the denominator.
pub fn whole_book_fraction(
    book: &Publication<'_>,
    position: ReadingPosition,
) -> Result<f64, ProgressError> {
    use ProgressError::{EmptyBook, InvalidPosition};

    let chapter = position.chapter.ok_or(InvalidPosition)? as usize;
    let byte = usize::try_from(position.byte_offset).map_err(|_| InvalidPosition)?;
    if chapter >= book.spine().len() {
        return Err(InvalidPosition);
    }

    let mut total = 0_u64;
    let mut before = None;
    for index in 0..book.spine().len() {
        let Some(section) = book
            .open_chapter(index)
            .map_err(ProgressError::Publication)?
        else {
            continue;
        };
        let text = section.text();
        let start = total;
        total = start
            .checked_add(text.chars().count() as u64)
            .ok_or(ProgressError::Publication(EpubError::Limit))?;
        if index == chapter {
            if byte >= text.len() || !text.is_char_boundary(byte) {
                return Err(InvalidPosition);
            }
            before = Some(start + text[..byte].chars().count() as u64);
        }
    }
    if total == 0 {
        return Err(EmptyBook);
    }
    Ok(before.ok_or(InvalidPosition)? as f64 / total as f64)
}
