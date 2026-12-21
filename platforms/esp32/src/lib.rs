//! Shared ESP32-S3 samples and display protocols. The firmware owns the pins.
#![no_std]

extern crate alloc;
#[cfg(feature = "sdcard")]
extern crate std;

#[cfg(feature = "sdcard")]
pub mod sdcard;
pub mod waveshare;

use alloc::{boxed::Box, rc::Rc};
use sinopia_core::{
    Frame, ProgressStore, Publication, TextReader, TextStyle, controls::ReaderScreen,
};
use sinopia_reader::Limits;
use sinopia_storage::MemoryProgressStore;

// Keep both inputs in read-only flash. A byte slice already implements ReadAt.
const BOOK: &[u8] = include_bytes!("../../../examples/the-tide-clock.epub");
const DEFAULT_SIZE: u16 = 24;
// One flash allocation shared by the bundled and card-backed readers.
static FONT: &[u8] = include_bytes!("../../desktop/assets/fonts/LiberationSerif-Regular.ttf");

/// CRC-32 of the packed desktop reference. Review the rendered page before
/// updating it when changing fonts, sample content, or rasterization.
pub const DESKTOP_CRC32: u32 = 0x221c_2c74;

pub fn render_sample(
    mut checkpoint: impl FnMut(&str),
) -> Result<Frame, Box<dyn core::error::Error>> {
    let mut frame = Limits::embedded().frame(480, 800)?;
    checkpoint("frame");
    render_page(&mut frame, checkpoint)?;
    Ok(frame)
}

fn render_page(
    frame: &mut Frame,
    mut checkpoint: impl FnMut(&str),
) -> Result<(), Box<dyn core::error::Error>> {
    let screen = sample_screen(frame, &mut checkpoint)?;
    screen.render(frame, FONT)?;
    checkpoint("rendered");
    Ok(())
}

/// Keep the streaming EPUB open across page turns. Both inputs live in flash.
pub fn sample_screen(
    frame: &Frame,
    mut checkpoint: impl FnMut(&str),
) -> Result<ReaderScreen<'static>, Box<dyn core::error::Error>> {
    let book = Rc::new(Publication::with_limits(BOOK, Limits::embedded().epub)?);
    checkpoint("opened");
    let reader =
        TextReader::from_publication(book.clone(), 0, FONT, frame, TextStyle::new(DEFAULT_SIZE))?;
    checkpoint("layout");

    // Exercise the storage boundary without mounting or modifying an SD card.
    let mut progress = MemoryProgressStore::default();
    progress.save(book.book_id(), reader.position())?;
    if book.saved_position(&mut progress)? != Some(reader.position()) {
        return Err("volatile progress round trip failed".into());
    }
    Ok(ReaderScreen::new(reader, FONT, DEFAULT_SIZE))
}

pub fn checksum(frame: &Frame) -> u32 {
    crc32fast::hash(frame.pixels())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::PixelFormat;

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
