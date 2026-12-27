//! Optional, on-demand cover art. Read only the active publication and
//! retain a single 4,032-byte thumbnail, never an open file or full image.
mod jpeg;
mod raster;
use alloc::{rc::Rc, vec::Vec};
use sinopia_core::{BookId, Frame, PixelFormat, Publication, TextReader};
use sinopia_device::x4_cover;
use sinopia_reader::Limits;
use sinopia_storage::ReadSeekReader;
use std::{fs::File, io::Read, path::Path};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

/// One absolute path from the visible shelf. Finish discovery and close
/// the file before allocating any codec buffers.
pub(crate) fn thumbnail(path: &Path) -> Option<Frame> {
    try_thumbnail(path).ok()
}

pub(crate) fn try_thumbnail(path: &Path) -> Art<Frame> {
    let (bytes, prepared) = from_path(path, true)?;
    let result = decode(&bytes);
    drop(bytes);
    if result.is_err() && prepared {
        return decode(&from_path(path, false)?.0);
    }
    result
}

pub(super) fn encoded(book: &Publication<'_>) -> Art<Vec<u8>> {
    book.cover_image(MAX_IMAGE)
        .map_err(|e| if e == "limit" { "source-limit" } else { e })
}

// Stable, non-identifying failure codes for the card history.
pub(crate) fn reason(code: &str) -> u32 {
    match code {
        "absent" => 1,
        "memory" => 2,
        "source-limit" => 3,
        "limit" => 4,
        "encoding" | "png" | "multi-scan" | "progressive" => 5,
        "metadata" | "conflict" | "wrapper" => 6,
        "read" => 7,
        _ => 8,
    }
}

#[inline(never)]
fn from_path(path: &Path, prefer_prepared: bool) -> Art<(Vec<u8>, bool)> {
    if !path.is_absolute() {
        return Err("read");
    }
    #[cfg(not(target_os = "espidf"))]
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("read");
    }
    // The library path has no Host. Check headroom for the embedded
    // archive/manifest limits before opening an additional publication.
    headroom(1024 * 1024)?;
    let source = ReadSeekReader::new(File::open(path).map_err(|_| "read")?);
    let book = Publication::with_limits(source, Limits::embedded().epub).map_err(|_| "read")?;
    if prefer_prepared && let Some(bytes) = prepared(&book, path) {
        return Ok((bytes, true));
    }
    encoded(&book).map(|bytes| (bytes, false))
}

const WIDTH: usize = 144;
const HEIGHT: usize = 224;
const THUMB: usize = WIDTH * HEIGHT / 8;
pub(super) const MAX_IMAGE: usize = x4_cover::MAX_BYTES;
const MAX_PIXELS: usize = 1_280_000;
const MAX_SIDE: usize = 1600;

type Art<T> = Result<T, &'static str>;

#[derive(Default)]
pub(super) struct Cache {
    pub(super) failure: Option<u32>,
    key: Option<(BookId, u32)>,
    thumbnail: Option<Rc<Frame>>,
}

impl Cache {
    // Keep a distinct frame for the firmware's compiled stack check.
    #[inline(never)]
    pub(super) fn get(
        &mut self,
        reader: &TextReader<'_>,
        path: &Path,
        available: bool,
    ) -> Option<Rc<Frame>> {
        let key = (
            reader.book_id(),
            crc32fast::hash(path.as_os_str().as_encoded_bytes()),
        );
        if self.key != Some(key) {
            self.thumbnail = None;
            self.key = None;
            match load(reader, path, available) {
                Ok(cover) => self.thumbnail = Some(Rc::new(cover)),
                Err(code) => {
                    // Fixed codes only. Never include a filename, a local
                    // book key, a title or a source/decoder error.
                    self.failure = Some(reason(code));
                    std::println!("Home cover fallback={code}");
                    if matches!(code, "memory" | "read") {
                        return None; // retry transient failures next visit
                    }
                }
            }
            self.key = Some(key);
        }
        // The overlay borrows the same immutable pixels through a shared
        // handle. Re-entering Home allocates no second thumbnail.
        self.thumbnail.clone()
    }
}

fn load(reader: &TextReader<'_>, path: &Path, available: bool) -> Art<Frame> {
    if !available {
        return Err("memory");
    }
    // Reuse the exact publication that supplies the acknowledged page.
    let book = reader.publication().ok_or("absent")?;
    if let Some(bytes) = prepared(book, path)
        && let Ok(frame) = decode(&bytes)
    {
        return Ok(frame);
    }
    decode(&encoded(book)?)
}

#[inline(never)]
pub(super) fn prepared(book: &Publication<'_>, path: &Path) -> Option<Vec<u8>> {
    let path = path.with_file_name(x4_cover::filename(book)?);
    let metadata = path.symlink_metadata().ok()?;
    let len = usize::try_from(metadata.len()).ok()?;
    if !metadata.is_file() || !(26..=MAX_IMAGE).contains(&len) {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mut header = [0; 26];
    file.read_exact(&mut header).ok()?;
    if &header[..16] != b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR" || header[24..] != [8, 0] {
        return None;
    }
    let width = u32::from_be_bytes(header[16..20].try_into().ok()?) as usize;
    let height = u32::from_be_bytes(header[20..24].try_into().ok()?) as usize;
    if !(1..=x4_cover::WIDTH).contains(&width) || !(1..=x4_cover::HEIGHT).contains(&height) {
        return None;
    }
    let mut bytes = gray_buffer(len).ok()?;
    bytes[..header.len()].copy_from_slice(&header);
    file.read_exact(&mut bytes[header.len()..]).ok()?;
    (file.read(&mut [0]).ok()? == 0).then_some(bytes)
}

fn dimensions(width: usize, height: usize) -> Art<usize> {
    if width == 0 || height == 0 {
        return Err("invalid");
    }
    if width > MAX_SIDE || height > MAX_SIDE || width * height > MAX_PIXELS {
        return Err("limit");
    }
    Ok(width * height)
}

fn gray_buffer(pixels: usize) -> Art<Vec<u8>> {
    let mut gray = Vec::new();
    gray.try_reserve_exact(pixels).map_err(|_| "memory")?;
    gray.resize(pixels, 0);
    Ok(gray)
}

// The codec crates allocate some internal buffers infallibly. Probe
// contiguous capacity while retaining the output and input, then give it
// back immediately for the decoder. This is a pressure guard, not a lock.
fn headroom(bytes: usize) -> Art<()> {
    Vec::<u8>::new()
        .try_reserve_exact(bytes)
        .map_err(|_| "memory")
}

// Keep the decoder's inline tables off the 48 KiB reader stack while
// parsing Huffman tables. The constructor also needs temporary space, so
// return from it before parsing. A failed reservation uses the drawn jacket.
#[inline(never)]
fn new_decoder(data: &[u8]) -> Option<Vec<JpegDecoder<ZCursor<&[u8]>>>> {
    let mut storage = Vec::new();
    storage.try_reserve_exact(1).ok()?;
    let options = DecoderOptions::new_safe()
        .set_strict_mode(true)
        .set_max_width(MAX_SIDE)
        .set_max_height(MAX_SIDE)
        .jpeg_set_max_scans(jpeg::SCANS)
        .jpeg_set_out_colorspace(ColorSpace::Luma);
    storage.push(JpegDecoder::new_with_options(ZCursor::new(data), options));
    Some(storage)
}

#[inline(never)]
fn decode(data: &[u8]) -> Art<Frame> {
    let mut result = Frame::with_format(WIDTH as u16, HEIGHT as u16, PixelFormat::Mono1, THUMB)
        .map_err(|_| "memory")?;
    render(data, &mut result)?;
    Ok(result)
}

#[inline(never)]
pub(super) fn render(data: &[u8], frame: &mut Frame) -> Art<()> {
    if data.len() > MAX_IMAGE {
        return Err("limit");
    }
    let (gray, width, height) = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        raster::png(data)?
    } else {
        jpeg_pixels(data)?
    };
    frame
        .fit_grayscale(&gray, width, height)
        .then_some(())
        .ok_or("invalid")
}

#[inline(never)]
fn jpeg_pixels(data: &[u8]) -> Art<(Vec<u8>, usize, usize)> {
    let coefficients = jpeg::preflight(data)?;
    headroom(256 * 1024)?;
    let mut storage = new_decoder(data).ok_or("memory")?;
    let decoder = storage.first_mut().ok_or("memory")?;
    decoder.decode_headers().map_err(|_| "invalid")?;
    let (width, height) = decoder.dimensions().ok_or("invalid")?;
    let pixels = dimensions(width, height)?;
    if decoder.output_buffer_size() != Some(pixels)
        || !matches!(
            decoder.input_colorspace(),
            Some(ColorSpace::YCbCr | ColorSpace::Luma)
        )
    {
        return Err("encoding");
    }
    let mut gray = gray_buffer(pixels)?;
    headroom(coefficients + 96 * 1024)?;
    decoder.decode_into(&mut gray).map_err(|_| "invalid")?;
    Ok((gray, width, height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::Publication;
    // The Tide Clock fixture with a synthetic 96x148 baseline JPEG gradient.
    const BOOK: &[u8] = include_bytes!("../../../tests/support/cover.epub");

    #[test]
    fn size_gates_precede_decoder_allocation() {
        assert_eq!(dimensions(1600, 800), Ok(MAX_PIXELS));
        assert_eq!(dimensions(1600, 801), Err("limit"));
        assert_eq!(dimensions(1, 1601), Err("limit"));
        assert_eq!(dimensions(usize::MAX, usize::MAX), Err("limit"));
        assert_eq!(dimensions(0, 1), Err("invalid"));
        assert_eq!(decode(&alloc::vec![0; MAX_IMAGE + 1]).unwrap_err(), "limit");
    }

    #[test]
    fn jpeg_dimensions_and_dither_are_bounded() {
        let book = Publication::open(BOOK).unwrap();
        let screen = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
        let reader = TextReader::from_publication(
            alloc::rc::Rc::new(book),
            0,
            crate::FONT,
            &screen,
            sinopia_core::TextStyle::new(24),
        )
        .unwrap();
        let bytes = reader.cover_jpeg(MAX_IMAGE).unwrap();
        let mut cache = Cache::default();
        let path = Path::new("test.epub");
        assert_eq!(load(&reader, path, false).unwrap_err(), "memory");
        assert!(cache.get(&reader, path, false).is_none());
        let cover = cache.get(&reader, path, true).unwrap();
        for _ in 0..50 {
            let redraw = cache.get(&reader, path, false).unwrap();
            assert!(Rc::ptr_eq(&cover, &redraw));
            assert_eq!(Rc::strong_count(&cover), 3);
        }
        assert_eq!(Rc::strong_count(&cover), 2);
        let old = Rc::downgrade(&cover);
        drop(cover);
        let other = TextReader::from_publication(
            Rc::new(Publication::open(crate::BOOK).unwrap()),
            0,
            crate::FONT,
            &screen,
            sinopia_core::TextStyle::new(24),
        )
        .unwrap();
        let other_path = Path::new("other.epub");
        assert_eq!(load(&other, other_path, true).unwrap_err(), "absent");
        assert!(cache.get(&other, other_path, true).is_none());
        assert!(old.upgrade().is_none());
        assert!(cache.key.is_some());
        assert!(cache.get(&reader, path, false).is_none());
        let art = cache.get(&reader, path, true).unwrap();
        assert_eq!(art.pixels().len(), 4032);
        let white = |row: usize| (0..144).filter(|x| art.gray_at(*x, row) > 0).count();
        assert!(white(2) < white(110) && white(110) < white(220));
        let mut split = bytes.clone();
        let scan = split.windows(2).position(|v| v == [255, 218]).unwrap();
        split[scan + 4] = 2;
        assert_eq!(jpeg::preflight(&split), Err("multi-scan"));
        let mut bad = bytes;
        let index = bad.windows(2).position(|v| v == [255, 192]).unwrap();
        bad[index + 1] = 194;
        assert_eq!(decode(&bad).unwrap_err(), "progressive");
        bad[index + 1] = 192;
        bad[index + 5..index + 9].fill(255);
        assert_eq!(decode(&bad).unwrap_err(), "limit");
        assert_eq!(decode(&[0; 16]).unwrap_err(), "invalid");
    }
}

#[cfg(test)]
#[path = "cover/fixtures.rs"]
mod fixtures;
