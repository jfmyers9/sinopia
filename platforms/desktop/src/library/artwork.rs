//! Bounded still-image decoding for jackets and illustrations. Publication resolves
//! the EPUB 2/3 declaration and checks archive integrity. Its source can
//! cancel during extraction. After that one bounded raster runs to completion.
//! Keep only the downsampled, opaque RGB pixels in the library cache.
mod vector;
use sinopia_core::Publication;
use sinopia_device::artwork::ENCODED_LIMIT;
pub(crate) use sinopia_device::artwork::{Raster, Thumbnail};
use sinopia_device::x4_cover;
use std::io;
pub(crate) use vector::illustration;
pub(super) fn thumbnail(book: &Publication<'_>) -> Option<Thumbnail> {
    let image = book.cover_image(ENCODED_LIMIT).ok()?;
    let raster = Raster::decode(&image)?;
    drop(image);
    raster.shrink()
}

/// Produce an opaque grayscale PNG only when the source exceeds the X4
/// display dimensions or encoded byte limit. Keep one desktop raster live.
pub(super) fn prepare_x4_cover(
    book: &Publication<'_>,
    check: impl Fn() -> io::Result<()>,
) -> io::Result<Option<Vec<u8>>> {
    check()?;
    let Ok(data) = book.cover_image(ENCODED_LIMIT) else {
        return Ok(None);
    };
    let Some(raster) = Raster::decode_when(&data, |width, height| {
        data.len() > x4_cover::MAX_BYTES || width > x4_cover::WIDTH || height > x4_cover::HEIGHT
    }) else {
        return Ok(None);
    };
    drop(data);
    let (width, height) = raster.fitted_size(x4_cover::WIDTH, x4_cover::HEIGHT);
    let mut gray = Vec::new();
    gray.try_reserve_exact(width * height)
        .map_err(io::Error::other)?;
    for y in 0..height {
        check()?;
        for x in 0..width {
            gray.push(raster.gray(x, y, width, height));
        }
    }
    drop(raster);
    let mut png = Vec::new();
    png.try_reserve_exact(x4_cover::MAX_BYTES)
        .map_err(io::Error::other)?;
    let mut encoder = png::Encoder::new(&mut png, width as u32, height as u32);
    encoder.set_color(png::ColorType::Grayscale);
    // The one-shot encoder falls back to stored blocks for incompressible
    // data. Even a full 480 × 800 Gray8 image fits with stored blocks.
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(io::Error::other)?;
    writer.write_image_data(&gray).map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)?;
    if png.len() > x4_cover::MAX_BYTES {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    check()?;
    Ok(Some(png))
}

/// Keep custom image decoding on the computer. Only a packed 480 × 800
/// monochrome frame crosses the serial port, never a host path or codec.
#[cfg(unix)]
pub(crate) fn sleep_image(path: &std::path::Path) -> Result<Vec<u8>, &'static str> {
    use sinopia_core::{Frame, PixelFormat};
    use std::{fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt};
    const READ: &str = "Choose a regular PNG or JPEG file up to 4 MiB.";
    const INVALID: &str =
        "Choose a valid still PNG or JPEG up to 4096 pixels per side and 8 megapixels.";
    const MEMORY: &str = "Insufficient memory to prepare the sleep image.";
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(READ);
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK | nix::libc::O_NOCTTY)
        .open(path)
        .map_err(|_| READ)?;
    let meta = file.metadata().map_err(|_| READ)?;
    if !meta.is_file() || !(1..=ENCODED_LIMIT as u64).contains(&meta.len()) {
        return Err(READ);
    }
    let mut data = Vec::new();
    data.try_reserve_exact(meta.len() as usize + 1)
        .map_err(|_| MEMORY)?;
    file.take(meta.len() + 1)
        .read_to_end(&mut data)
        .map_err(|_| READ)?;
    if data.len() as u64 != meta.len() {
        return Err(READ);
    }
    let image = Raster::decode(&data).ok_or(INVALID)?;
    drop(data);
    let (width, height) = (image.width(), image.height());
    let gray = image.into_gray();
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).map_err(|_| MEMORY)?;
    if !frame.fit_grayscale(&gray, width, height) {
        return Err(INVALID);
    }
    Ok(frame.pixels().to_vec())
}

#[cfg(test)]
mod tests;
