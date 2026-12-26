//! Preflight before zune allocates progressive coefficient planes.
use super::{Art, dimensions};

pub(super) const SCANS: usize = 16;
// Keep output + all planes below 2 MB. The firmware's admission check
// allows 2.5 MB free with a largest block of 1.6 MB.
const MAX_PLANES: usize = 1_500_000;

fn coefficients(width: usize, height: usize, components: &[u8]) -> Art<usize> {
    // zune 0.5.15 allocates 64 i16 coefficients per component block,
    // including chroma even when the requested output is just luma.
    let (x, y, blocks) = match components {
        [_, 0x11, _] => (1, 1, 1),
        [_, sampling, _, _, 0x11, _, _, 0x11, _] => match sampling {
            0x11 => (1, 1, 3),
            0x21 => (2, 1, 4),
            0x22 => (2, 2, 6),
            _ => return Err("encoding"),
        },
        _ => return Err("encoding"),
    };
    let bytes = width.div_ceil(8 * x) * height.div_ceil(8 * y) * blocks * 128;
    if bytes > MAX_PLANES || bytes + width * height > 2_000_000 {
        return Err("limit");
    }
    Ok(bytes)
}

// Skip stuffed bytes and restart markers, leaving the next segment intact.
fn after_scan(data: &[u8]) -> Art<&[u8]> {
    let mut bytes = data;
    while let Some(index) = bytes.iter().position(|&b| b == 0xff) {
        bytes = &bytes[index..];
        match bytes.get(1).ok_or("invalid")? {
            0 | 0xd0..=0xd7 => bytes = &bytes[2..],
            _ => return Ok(bytes),
        }
    }
    Err("invalid")
}

pub(super) fn preflight(data: &[u8]) -> Art<usize> {
    let mut buf = data.strip_prefix(&[0xff, 0xd8]).ok_or("invalid")?;
    let mut components = None;
    let mut planes = 0;
    let mut scans = 0;
    for _ in 0..128 {
        buf = buf.strip_prefix(&[0xff]).ok_or("invalid")?;
        while buf.first() == Some(&0xff) {
            buf = &buf[1..];
        }
        let (&marker, rest) = buf.split_first().ok_or("invalid")?;
        if marker == 0xd9 && rest.is_empty() && scans != 0 {
            return Ok(planes);
        }
        if scans > 0 && planes == 0 {
            return Err("multi-scan");
        }
        let [hi, lo, ..] = *rest else {
            return Err("invalid");
        };
        let len = usize::from(u16::from_be_bytes([hi, lo]));
        let payload = rest.get(2..len).ok_or("invalid")?;
        buf = &rest[len..];
        match marker {
            0xc0 | 0xc2 if components.is_none() => {
                let [8, h1, h2, w1, w2, count, channels @ ..] = payload else {
                    return Err("encoding");
                };
                if !matches!(count, 1 | 3) || channels.len() != 3 * usize::from(*count) {
                    return Err("encoding");
                }
                let width = usize::from(u16::from_be_bytes([*w1, *w2]));
                let height = usize::from(u16::from_be_bytes([*h1, *h2]));
                dimensions(width, height)?;
                if marker == 0xc2 {
                    planes = coefficients(width, height, channels)?;
                }
                components = Some(*count);
            }
            0xda => {
                let count = components.ok_or("invalid")?;
                let n = *payload.first().ok_or("invalid")?;
                if planes == 0 && n != count {
                    return Err("multi-scan");
                }
                if n == 0 || n > count || payload.len() != 4 + 2 * usize::from(n) {
                    return Err("invalid");
                }
                if planes > 0 {
                    let spectral = &payload[payload.len() - 3..];
                    // DC scans cover only coefficient zero. AC scans
                    // carry a single component and never include DC.
                    let high = spectral[2] >> 4;
                    let low = spectral[2] & 15;
                    if low > 13
                        || high > 13
                        || (high != 0 && high != low + 1)
                        || (scans == 0 && (spectral[0] != 0 || high != 0))
                        || (spectral[0] == 0 && spectral[1] != 0)
                        || (spectral[0] != 0 && n != 1)
                        || spectral[0] > spectral[1]
                        || spectral[1] > 63
                    {
                        return Err("progressive");
                    }
                }
                scans += 1;
                if scans > SCANS {
                    return Err("limit");
                }
                buf = after_scan(buf)?;
            }
            0xc4 | 0xdb | 0xdd | 0xe0..=0xef | 0xfe => {}
            _ => return Err("encoding"),
        }
    }
    Err("limit")
}
