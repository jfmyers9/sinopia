//! Optional, on-demand cover art. Read only the active publication and
//! retain a single 4,032-byte thumbnail, never an open file or full JPEG.
use alloc::{rc::Rc, vec::Vec};
use sinopia_core::{BookId, Frame, PixelFormat, TextReader};
use std::path::Path;
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

const WIDTH: usize = 144;
const HEIGHT: usize = 224;
const THUMB: usize = WIDTH * HEIGHT / 8;
const MAX_JPEG: usize = 192 * 1024;
const MAX_PIXELS: usize = 1_280_000;

#[derive(Default)]
pub(super) struct Cache {
    key: Option<(BookId, u32)>,
    thumbnail: Option<Rc<Frame>>,
}

fn empty() -> Option<Frame> {
    Frame::with_format(WIDTH as u16, HEIGHT as u16, PixelFormat::Mono1, THUMB).ok()
}

impl Cache {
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
            if !available {
                return None;
            }
            self.thumbnail = reader
                .cover_jpeg(MAX_JPEG)
                .and_then(|bytes| decode(&bytes))
                .map(Rc::new);
            self.key = Some(key);
        }
        // The overlay borrows the same immutable pixels through a shared
        // handle. Re-entering Home allocates no second thumbnail.
        self.thumbnail.clone()
    }
}

// Progressive or split-scan images can require full coefficient planes.
// Admit only a baseline frame with all components in its first scan.
// The decoder handles JPEG syntax and validates the actual entropy stream.
fn single_scan(data: &[u8]) -> Option<()> {
    let mut buf = data.strip_prefix(&[0xff, 0xd8])?;
    let mut components = None;
    for _ in 0..128 {
        buf = buf.strip_prefix(&[0xff])?;
        while buf.first() == Some(&0xff) {
            buf = &buf[1..];
        }
        let (&marker, rest) = buf.split_first()?;
        let len = usize::from(u16::from_be_bytes(rest.get(..2)?.try_into().ok()?));
        let payload = rest.get(2..len)?;
        buf = rest.get(len..)?;
        match marker {
            0xc0 if components.is_none() => {
                let count = *payload.get(5)?;
                if payload[0] != 8 || !matches!(count, 1 | 3) {
                    return None;
                }
                components = Some(count);
            }
            0xda => {
                if *payload.first()? != components? {
                    return None;
                }
                let mut entropy = buf.strip_suffix(&[0xff, 0xd9])?.iter();
                while let Some(&byte) = entropy.next() {
                    if byte == 0xff && !matches!(*entropy.next()?, 0 | 0xd0..=0xd7) {
                        return None;
                    }
                }
                return Some(());
            }
            0xc4 | 0xdb | 0xdd | 0xe0..=0xef | 0xfe => {}
            _ => return None,
        }
    }
    None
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
        .set_max_width(1600)
        .set_max_height(1600)
        .jpeg_set_max_scans(1)
        .jpeg_set_out_colorspace(ColorSpace::Luma);
    storage.push(JpegDecoder::new_with_options(ZCursor::new(data), options));
    Some(storage)
}

fn decode(data: &[u8]) -> Option<Frame> {
    if data.len() > MAX_JPEG {
        return None;
    }
    single_scan(data)?;
    let mut storage = new_decoder(data)?;
    let decoder = storage.first_mut()?;
    decoder.decode_headers().ok()?;
    let (width, height) = decoder.dimensions()?;
    let pixels = width.checked_mul(height)?;
    if pixels == 0
        || pixels > MAX_PIXELS
        || decoder.output_buffer_size()? != pixels
        || !matches!(
            decoder.input_colorspace()?,
            ColorSpace::YCbCr | ColorSpace::Luma
        )
    {
        return None;
    }
    let mut gray = Vec::new();
    gray.try_reserve_exact(pixels).ok()?;
    gray.resize(pixels, 0);
    decoder.decode_into(&mut gray).ok()?;
    let mut result = empty()?;
    result.clear();
    let w = WIDTH.min((width * HEIGHT / height).max(1));
    let h = HEIGHT.min((height * WIDTH / width).max(1));
    // Ordered dithering uses no error buffer. Average the source rectangle
    // to preserve narrow lettering on high-resolution covers.
    const BAYER: [[usize; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    for y in 0..h {
        let top = y * height / h;
        let bottom = ((y + 1) * height / h).max(top + 1);
        for x in 0..w {
            let left = x * width / w;
            let right = ((x + 1) * width / w).max(left + 1);
            let mut sum = 0usize;
            for row in top..bottom {
                for &v in &gray[row * width + left..row * width + right] {
                    sum += usize::from(v);
                }
            }
            let threshold = BAYER[y % 4][x % 4] * 16 + 8;
            if sum < threshold * (right - left) * (bottom - top) {
                result.set_gray(x + (WIDTH - w) / 2, y + (HEIGHT - h) / 2, 0);
            }
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::Publication;
    // The Tide Clock fixture with a synthetic 96x148 baseline JPEG gradient.
    const BOOK: &[u8] = include_bytes!("../../../tests/support/cover.epub");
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
        let bytes = reader.cover_jpeg(MAX_JPEG).unwrap();
        let mut cache = Cache::default();
        let path = Path::new("test.epub");
        assert!(cache.get(&reader, path, false).is_none());
        let cover = cache.get(&reader, path, true).unwrap();
        for _ in 0..50 {
            let redraw = cache.get(&reader, path, false).unwrap();
            assert!(Rc::ptr_eq(&cover, &redraw));
            assert_eq!(Rc::strong_count(&cover), 3);
        }
        assert_eq!(Rc::strong_count(&cover), 2);
        let art = decode(&bytes).unwrap();
        assert_eq!(art.pixels().len(), 4032);
        let white = |row: usize| (0..144).filter(|x| art.gray_at(*x, row) > 0).count();
        assert!(white(2) < white(110) && white(110) < white(220));
        let mut split = bytes.clone();
        let scan = split.windows(2).position(|v| v == [255, 218]).unwrap();
        split[scan + 4] = 2;
        assert!(single_scan(&split).is_none());
        let mut bad = bytes;
        let index = bad.windows(2).position(|v| v == [255, 192]).unwrap();
        bad[index + 1] = 194;
        assert!(decode(&bad).is_none());
        bad[index + 1] = 192;
        bad[index + 5..index + 9].fill(255);
        assert!(decode(&bad).is_none());
        assert!(decode(&[0; 16]).is_none());
    }
}
