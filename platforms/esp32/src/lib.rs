//! Display-independent ESP32-S3 bring-up. The host and firmware run this
//! same code. Only the firmware queries ESP-IDF or handles serial output.
#![no_std]

extern crate alloc;

use alloc::{boxed::Box, rc::Rc};
use sinopia_core::{
    EpubLimits, Frame, PixelFormat, ProgressStore, Publication, TextReader, TextStyle, View,
};
use sinopia_storage::MemoryProgressStore;

// Keep both inputs in read-only flash. A byte slice already implements ReadAt.
const BOOK: &[u8] = include_bytes!("../../../examples/the-tide-clock.epub");
const FONT: &[u8] = include_bytes!("../../desktop/assets/fonts/LiberationSerif-Regular.ttf");

/// CRC-32 of the packed desktop reference. Review the rendered page before
/// updating it when changing fonts, sample content, or rasterization.
pub const DESKTOP_CRC32: u32 = 0x221c_2c74;

pub fn render_sample(
    mut checkpoint: impl FnMut(&str),
) -> Result<Frame, Box<dyn core::error::Error>> {
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000)?;
    checkpoint("frame");

    let book = Rc::new(Publication::with_limits(BOOK, EpubLimits::embedded())?);
    checkpoint("opened");
    let reader = TextReader::from_publication(book.clone(), 0, FONT, &frame, TextStyle::new(24))?;
    checkpoint("layout");
    reader.render(&mut frame);
    checkpoint("rendered");

    // Exercise the storage boundary without mounting or modifying an SD card.
    let mut progress = MemoryProgressStore::default();
    progress.save(book.book_id(), reader.position())?;
    if book.saved_position(&mut progress)? != Some(reader.position()) {
        return Err("volatile progress round trip failed".into());
    }
    Ok(frame)
}

pub fn checksum(frame: &Frame) -> u32 {
    crc32fast::hash(frame.pixels())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x4_pro_sample_matches_desktop() {
        let frame = render_sample(|_| {}).unwrap();
        assert_eq!(
            (frame.width(), frame.height(), frame.stride()),
            (480, 800, 60)
        );
        assert_eq!(frame.format(), PixelFormat::Mono1);
        assert_eq!(frame.pixels().len(), 48_000);
        assert_eq!(checksum(&frame), DESKTOP_CRC32);
    }
}
