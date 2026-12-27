//! Bounded still-image decoding for jackets and illustrations. Publication resolves
//! the EPUB 2/3 declaration and checks archive integrity. Its source can
//! cancel during extraction. After that one bounded raster runs to completion.
//! Keep only the downsampled, opaque RGB pixels in the library cache.
mod vector;
use sinopia_core::Publication;
use sinopia_device::x4_cover;
use std::io::{self, Cursor};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

const WIDTH: usize = 384;
const HEIGHT: usize = 576;
const ENCODED_LIMIT: usize = 4 << 20;
const MAX_SIDE: usize = 4096;
const MAX_PIXELS: usize = 8 << 20;

#[derive(Debug)]
pub(super) struct Thumbnail {
    pub(super) width: usize,
    pub(super) height: usize,
    /// Row-major, packed as 0x00RRGGBB for the desktop window.
    pub(super) pixels: Vec<u32>,
}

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
            let [r, g, b] = raster.sample(x, y, width, height);
            gray.push(((77 * r + 150 * g + 29 * b + 128) >> 8) as u8);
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
    let mut image = Raster::decode(&data).ok_or(INVALID)?;
    drop(data);
    // Collapse RGB(A) to luminance in place, compositing alpha on white.
    for i in 0..image.width * image.height {
        let j = i * image.channels;
        let [r, g, b] = on_white(&image.bytes[j..j + image.channels]);
        image.bytes[i] = ((77 * r + 150 * g + 29 * b + 128) >> 8) as u8;
    }
    image.bytes.truncate(image.width * image.height);
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).map_err(|_| MEMORY)?;
    if !frame.fit_grayscale(&image.bytes, image.width, image.height) {
        return Err(INVALID);
    }
    Ok(frame.pixels().to_vec())
}

pub(crate) struct Raster {
    pub(crate) width: usize,
    pub(crate) height: usize,
    channels: usize,
    bytes: Vec<u8>,
}

fn dimensions(w: usize, h: usize) -> bool {
    (1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h) && w * h <= MAX_PIXELS
}

impl Raster {
    pub(crate) fn decode(data: &[u8]) -> Option<Self> {
        Self::decode_when(data, |_, _| true)
    }

    fn decode_when(data: &[u8], use_size: impl FnOnce(usize, usize) -> bool) -> Option<Self> {
        if data.len() > ENCODED_LIMIT {
            return None;
        }
        if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            png(data, use_size)
        } else if data.starts_with(&[0xff, 0xd8]) {
            jpeg(data, use_size)
        } else {
            None
        }
    }

    // Up to 32 MiB of output. PNG row buffers and JPEG coefficient
    // planes belong to the codec and are released before shrinking.
    fn new(width: usize, height: usize, channels: usize) -> Option<Self> {
        if !dimensions(width, height) || !(1..=4).contains(&channels) {
            return None;
        }
        let len = width * height * channels;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).ok()?;
        bytes.resize(len, 0);
        Some(Self {
            width,
            height,
            channels,
            bytes,
        })
    }

    // Area-filter the portion of the source covered by one output pixel.
    // Every sample covers width * height source units, even when zoomed.
    // The channel sums fit in u32 at MAX_PIXELS. No enlarged raster is allocated.
    pub(crate) fn sample(&self, x: usize, y: usize, width: usize, height: usize) -> [u32; 3] {
        let area = (self.width * self.height) as u32;
        let top = y * self.height;
        let bottom = top + self.height;
        let left = x * self.width;
        let right = left + self.width;
        let mut sum = [area / 2; 3];
        for row in top / height..bottom.div_ceil(height) {
            let dy = bottom.min((row + 1) * height) - top.max(row * height);
            for col in left / width..right.div_ceil(width) {
                let dx = right.min((col + 1) * width) - left.max(col * width);
                let start = (row * self.width + col) * self.channels;
                let sample = &self.bytes[start..start + self.channels];
                let weight = (dx * dy) as u32;
                let [r, g, b] = on_white(sample);
                if weight == area {
                    return [r, g, b];
                }
                sum[0] += r * weight;
                sum[1] += g * weight;
                sum[2] += b * weight;
            }
        }
        sum.map(|v| v / area)
    }

    fn fitted_size(&self, max_width: usize, max_height: usize) -> (usize, usize) {
        let width = self
            .width
            .min(max_width)
            .min((self.width * max_height / self.height).max(1));
        let height = self
            .height
            .min(max_height)
            .min((self.height * max_width / self.width).max(1));
        (width, height)
    }

    fn shrink(&self) -> Option<Thumbnail> {
        let (width, height) = self.fitted_size(WIDTH, HEIGHT);
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(width * height).ok()?;
        for y in 0..height {
            for x in 0..width {
                let [r, g, b] = self.sample(x, y, width, height);
                pixels.push(r << 16 | g << 8 | b);
            }
        }
        Some(Thumbnail {
            width,
            height,
            pixels,
        })
    }
}

fn on_white(sample: &[u8]) -> [u32; 3] {
    let [r, g, b, a] = match *sample {
        [v] => [v, v, v, 255],
        [v, a] => [v, v, v, a],
        [r, g, b] => [r, g, b, 255],
        [r, g, b, a] => [r, g, b, a],
        _ => unreachable!(),
    };
    if a == 255 {
        [r, g, b].map(u32::from)
    } else {
        [r, g, b].map(|v| 255 - ((255 - u32::from(v)) * u32::from(a) + 127) / 255)
    }
}

fn jpeg(data: &[u8], use_size: impl FnOnce(usize, usize) -> bool) -> Option<Raster> {
    let options = DecoderOptions::new_safe()
        .set_strict_mode(true)
        .set_max_width(MAX_SIDE)
        .set_max_height(MAX_SIDE)
        .jpeg_set_max_scans(16)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(data), options);
    decoder.decode_headers().ok()?;
    let (w, h) = decoder.dimensions()?;
    if !use_size(w, h) {
        return None;
    }
    let mut image = Raster::new(w, h, 3)?;
    if decoder.output_colorspace()? != ColorSpace::RGB
        || decoder.output_buffer_size()? != image.bytes.len()
    {
        return None;
    }
    decoder.decode_into(&mut image.bytes).ok()?;
    Some(image)
}

fn png(data: &[u8], use_size: impl FnOnce(usize, usize) -> bool) -> Option<Raster> {
    let mut options = png::DecodeOptions::default();
    options.set_ignore_text_chunk(true);
    options.set_ignore_iccp_chunk(true);
    options.set_ignore_checksums(false);
    options.set_skip_ancillary_crc_failures(false);
    let mut decoder = png::Decoder::new_with_options(Cursor::new(data), options);
    decoder.set_limits(png::Limits { bytes: 1 << 20 });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let info = decoder.read_header_info().ok()?;
    let (width, height) = (info.width as usize, info.height as usize);
    if !dimensions(width, height) || !use_size(width, height) {
        return None;
    }
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    let (color, depth) = reader.output_color_type();
    if info.animation_control.is_some()
        || info.frame_control.is_some()
        || color == png::ColorType::Indexed
        || depth != png::BitDepth::Eight
    {
        return None;
    }
    let mut image = Raster::new(info.width as usize, info.height as usize, color.samples())?;
    if reader.output_buffer_size()? != image.bytes.len() {
        return None;
    }
    reader.next_frame(&mut image.bytes).ok()?;
    reader.finish().ok()?;
    Some(image)
}

#[cfg(test)]
mod tests;
