//! Prepared artwork exchanged between Desktop and the X4 Pro.
use sinopia_core::Publication;

pub const WIDTH: usize = 480;
pub const HEIGHT: usize = 800;
pub const MAX_BYTES: usize = 384 * 1024;

/// Name in the book's folder, keyed by edition and encoded artwork.
/// Renames within the folder keep the cover.
pub fn filename(book: &Publication<'_>) -> Option<String> {
    let (size, crc) = book.cover_image_key()?;
    Some(format!(
        ".{}-{size:x}-{crc:08x}.x4-cover.png",
        book.book_id()
    ))
}
