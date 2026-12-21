//! Virtual X4 Pro panel assumption: clockwise rotation maps portrait (x, y)
//! to native (799 - y, x). Physical controller orientation is unverified.
use sinopia_core::{Frame, PixelFormat};

const WIDTH: usize = 480;
const HEIGHT: usize = 800;
const STRIDE: usize = WIDTH / 8;

/// Scan a caller-validated 480 × 800 Mono1 frame in native row order.
/// One 100-byte scratch row, no heap allocation. Each callback follows 800
/// bit samples and can stop the transfer immediately by returning an error.
pub fn scan<E>(
    frame: &Frame,
    mut write: impl FnMut(usize, &[u8]) -> Result<(), E>,
) -> Result<(), E> {
    debug_assert_eq!((frame.width(), frame.height()), (WIDTH, HEIGHT));
    debug_assert_eq!(frame.format(), PixelFormat::Mono1);

    // Eight consecutive portrait rows supply one native byte. Visit groups
    // bottom to top. Within a group the top pixel becomes the low bit, so
    // native pixels still run MSB first with white encoded as one.
    let (groups, _) = frame.pixels().as_chunks::<{ 8 * STRIDE }>();
    let mut row = [0u8; HEIGHT / 8];
    for x in 0..WIDTH {
        let column = x / 8;
        let shift = 7 - x % 8;
        for (out, group) in row.iter_mut().zip(groups.iter().rev()) {
            let mut packed = 0;
            for bit in 0..8 {
                packed |= ((group[bit * STRIDE + column] >> shift) & 1) << bit;
            }
            *out = packed;
        }
        write(x, &row)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn white() -> Frame {
        Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap()
    }

    #[test]
    fn corners_and_byte_boundaries_rotate_clockwise() {
        let mut frame = white();
        for (x, y) in [
            (0, 0),
            (0, 799),
            (479, 0),
            (479, 799),
            (7, 792),
            (7, 791),
            (8, 1),
            (478, 798),
        ] {
            frame.set_gray(x, y, 0);
        }
        let mut next = 0;
        scan::<()>(&frame, |y, row| {
            assert_eq!(y, next);
            assert_eq!(row.len(), 100);
            for (i, &byte) in row.iter().enumerate() {
                let expected = match (y, i) {
                    (0 | 479, 0) | (7, 1) => 0x7f,
                    (0 | 479, 99) | (7, 0) => 0xfe,
                    (8, 99) => 0xfd,
                    (478, 0) => 0xbf,
                    _ => 0xff,
                };
                assert_eq!(byte, expected, "native row {y}, byte {i}");
            }
            next += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(next, 480);
    }

    #[test]
    fn inverse_rotation_matches_every_pixel_of_the_desktop_reference_page() {
        let frame = crate::render_sample(|_| {}).unwrap();
        assert_eq!(crate::checksum(&frame), crate::DESKTOP_CRC32);
        scan::<()>(&frame, |y, row| {
            for x in 0..800 {
                let white = row[x / 8] & (0x80 >> (x % 8)) != 0;
                assert_eq!(white, frame.gray_at(y, 799 - x) == 255, "native ({x}, {y})");
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn failed_row_is_never_retried_or_followed_by_another_write() {
        let frame = white();
        for fail in [0, 239, 479] {
            let mut calls = 0;
            let result = scan(&frame, |y, _| {
                calls += 1;
                if y == fail { Err(y) } else { Ok(()) }
            });
            assert_eq!(result, Err(fail));
            assert_eq!(calls, fail + 1);
        }
    }
}
