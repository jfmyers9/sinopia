//! Decode PNG a row at a time into one grayscale plane. Never allocate
//! an RGBA canvas or decompress profiles and text supplied by the book.
use super::{Art, MAX_PIXELS, dimensions, gray_buffer, headroom};
use alloc::vec::Vec;
use png::{ColorType, DecodeOptions, Decoder, InterlaceInfo, Limits, Transformations};
use std::io::Cursor;

#[inline(never)]
pub(super) fn png(data: &[u8]) -> Art<(Vec<u8>, usize, usize)> {
    if data.get(8..16) != Some(b"\x00\x00\x00\rIHDR") {
        return Err("invalid");
    }
    let header = data.get(16..26).ok_or("invalid")?;
    let width = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
    let height = u32::from_be_bytes(header[4..8].try_into().unwrap()) as usize;
    let pixels = dimensions(width, height)?;
    let raw_channels = match header[9] {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return Err("encoding"),
    };
    // Bound the unfiltered bytes too (16-bit input can double the work).
    if pixels * raw_channels * usize::from(header[8]) > MAX_PIXELS * 4 * 8 {
        return Err("limit");
    }
    let mut gray = gray_buffer(pixels)?;
    headroom(384 * 1024)?;
    let mut options = DecodeOptions::default();
    options.set_ignore_text_chunk(true);
    options.set_ignore_iccp_chunk(true);
    options.set_ignore_checksums(false);
    options.set_skip_ancillary_crc_failures(false);
    let mut decoder = Decoder::new_with_options(Cursor::new(data), options);
    decoder.set_limits(Limits { bytes: 128 * 1024 });
    decoder.set_transformations(Transformations::normalize_to_color8());
    let mut image = decoder.read_info().map_err(|_| "invalid")?;
    if image.info().animation_control.is_some() || image.info().frame_control.is_some() {
        return Err("encoding");
    }
    let color = image.output_color_type().0;
    if color == ColorType::Indexed {
        return Err("encoding");
    }
    let channels = color.samples();
    let mut line = gray_buffer(width)?;
    let mut written = 0;
    while let Some(row) = image.next_interlaced_row().map_err(|_| "invalid")? {
        let samples = row.data().chunks_exact(channels);
        let n = samples.len();
        let dst = line.get_mut(..n).ok_or("invalid")?;
        for (out, p) in dst.iter_mut().zip(samples) {
            let luma = if channels < 3 {
                u32::from(p[0])
            } else {
                (77 * u32::from(p[0]) + 150 * u32::from(p[1]) + 29 * u32::from(p[2]) + 128) >> 8
            };
            let alpha = if channels % 2 == 0 {
                u32::from(p[channels - 1])
            } else {
                255
            };
            *out = (255 - ((255 - luma) * alpha + 127) / 255) as u8;
        }
        match row.interlace() {
            InterlaceInfo::Null(_) => gray
                .get_mut(written..written + n)
                .ok_or("invalid")?
                .copy_from_slice(dst),
            InterlaceInfo::Adam7(pass) => {
                png::expand_interlaced_row(&mut gray, width, dst, pass, 8)
            }
        }
        written += n;
    }
    image.finish().map_err(|_| "invalid")?;
    if written != pixels {
        return Err("invalid");
    }
    Ok((gray, width, height))
}
