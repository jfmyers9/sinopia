//! Bounded still-image decoding for filesystem hosts. The caller chooses
//! the encoded and decoded limits within the hard decoder ceilings.
use std::io::Cursor;
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

const WIDTH: usize = 384;
const HEIGHT: usize = 576;
pub const ENCODED_LIMIT: usize = 4 << 20;
pub const MAX_SIDE: usize = 4096;
const MAX_PIXELS: usize = 8 << 20;

#[derive(Debug)]
pub struct Thumbnail {
    pub width: usize,
    pub height: usize,
    /// Row-major, packed as 0x00RRGGBB for the desktop window.
    pub pixels: Vec<u32>,
}

pub struct Raster {
    width: usize,
    height: usize,
    channels: usize,
    bytes: Vec<u8>,
}

pub fn dimensions(w: usize, h: usize) -> bool {
    (1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h) && w * h <= MAX_PIXELS
}

impl Raster {
    pub fn width(&self) -> usize {
        self.width
    }
    pub fn height(&self) -> usize {
        self.height
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn gray(&self, x: usize, y: usize, width: usize, height: usize) -> u8 {
        let [r, g, b] = self.sample(x, y, width, height);
        ((77 * r + 150 * g + 29 * b + 128) >> 8) as u8
    }
    pub fn into_gray(mut self) -> Vec<u8> {
        for i in 0..self.width * self.height {
            let j = i * self.channels;
            let [r, g, b] = on_white(&self.bytes[j..j + self.channels]);
            self.bytes[i] = ((77 * r + 150 * g + 29 * b + 128) >> 8) as u8;
        }
        self.bytes.truncate(self.width * self.height);
        self.bytes
    }
    pub fn decode(data: &[u8]) -> Option<Self> {
        Self::decode_when(data, |_, _| true)
    }

    pub fn decode_when(data: &[u8], use_size: impl FnOnce(usize, usize) -> bool) -> Option<Self> {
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
    pub fn new(width: usize, height: usize, channels: usize) -> Option<Self> {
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
    pub fn sample(&self, x: usize, y: usize, width: usize, height: usize) -> [u32; 3] {
        // A missing target pixel has the same white background as alpha.
        if x >= width
            || y >= height
            || width > usize::MAX / self.width
            || height > usize::MAX / self.height
        {
            return [255; 3];
        }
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

    pub fn fitted_size(&self, max_width: usize, max_height: usize) -> (usize, usize) {
        let width = self
            .width
            .min(max_width)
            .min((self.width.saturating_mul(max_height) / self.height).max(1));
        let height = self
            .height
            .min(max_height)
            .min((self.height.saturating_mul(max_width) / self.width).max(1));
        (width, height)
    }

    pub fn shrink(&self) -> Option<Thumbnail> {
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
    if !dimensions(w, h) || !use_size(w, h) {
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

#[test]
fn invalid_sampling_targets_are_white() {
    let image = Raster::new(2, 2, 3).unwrap();
    assert_eq!(image.gray(0, 0, 0, 0), 255);
    assert_eq!(image.sample(4, 1, 4, 2), [255; 3]);
    assert_eq!(image.gray(0, 2, 4, 2), 255);
    assert_eq!(image.gray(usize::MAX - 1, 0, usize::MAX, 1), 255);
}
