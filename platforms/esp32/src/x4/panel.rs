//! Virtual X4 Pro panel assumption: clockwise rotation maps portrait (x, y)
//! to native (799 - y, x). The QY board uses a separate wire order.
use sinopia_core::{Display, Frame, PixelFormat};
use std::io;

const WIDTH: usize = 480;
const HEIGHT: usize = 800;
const STRIDE: usize = WIDTH / 8;

/// Virtual poll budget per refresh. This is a count, not a hardware timing.
pub const MAX_BUSY_POLLS: usize = 8;

/// Synchronous virtual transport. Each call must do bounded work. Stage
/// rows until acknowledge succeeds. Abort must discard any staged state
/// even if begin itself failed. No controller commands are implied.
pub trait Transport {
    fn begin(&mut self) -> io::Result<()>;
    fn write_row(&mut self, index: usize, row: &[u8]) -> io::Result<()>;
    fn refresh(&mut self) -> io::Result<()>;
    /// Sample once. Return true if still busy.
    fn busy(&mut self) -> io::Result<bool>;
    fn acknowledge(&mut self) -> io::Result<()>;
    fn abort(&mut self);
}

/// Only a successful acknowledgement completes a presentation.
pub struct Driver<T> {
    transport: T,
    transfer_crc: Option<u32>,
}

impl<T: Transport> Driver<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            transfer_crc: None,
        }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Native bytes of the latest complete transfer, even when refresh
    /// or acknowledgement failed. Never treat this as a displayed anchor.
    pub fn transfer_crc(&self) -> Option<u32> {
        self.transfer_crc
    }

    fn transact(&mut self, frame: &Frame, prepare: &mut dyn FnMut()) -> io::Result<()> {
        self.transport.begin()?;
        let mut hash = crc32fast::Hasher::new();
        scan(frame, |index, bytes| {
            self.transport.write_row(index, bytes)?;
            hash.update(bytes);
            Ok::<_, io::Error>(())
        })?;
        self.transfer_crc = Some(hash.finalize());
        self.transport.refresh()?;
        for poll in 0..MAX_BUSY_POLLS {
            if !self.transport.busy()? {
                return self.transport.acknowledge();
            }
            if poll == 0 {
                prepare();
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }
}

impl<T: Transport> Display for Driver<T> {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.present_with_work(frame, &mut || {})
    }

    fn present_with_work(&mut self, frame: &Frame, prepare: &mut dyn FnMut()) -> io::Result<()> {
        self.transfer_crc = None;
        if (frame.width(), frame.height(), frame.format()) != (WIDTH, HEIGHT, PixelFormat::Mono1) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.transact(frame, prepare)
            .inspect_err(|_| self.transport.abort())
    }
}

/// Scan a caller-validated 480 × 800 Mono1 frame in native row order.
/// One 100-byte scratch row, no heap allocation. Each callback follows 800
/// bit samples and can stop the transfer immediately by returning an error.
pub fn scan<E>(frame: &Frame, write: impl FnMut(usize, &[u8]) -> Result<(), E>) -> Result<(), E> {
    rows(frame, 0..WIDTH, write)
}

/// Send native rows 479 through 0 for bottom-up controllers. Each row
/// retains the same index and bit order as in [`scan`].
pub fn scan_reversed<E>(
    frame: &Frame,
    write: impl FnMut(usize, &[u8]) -> Result<(), E>,
) -> Result<(), E> {
    rows(frame, (0..WIDTH).rev(), write)
}

/// QY UC8179 DTM2 on the X4 Pro. The gate order is already reversed by
/// the controller. Wire row x runs from portrait y=0 to 799, MSB first.
pub fn scan_qy<E>(
    frame: &Frame,
    mut write: impl FnMut(usize, &[u8]) -> Result<(), E>,
) -> Result<(), E> {
    scan_qy_bands(frame, |first, rows| {
        for (n, row) in rows.iter().enumerate() {
            write(first + n, row)?;
        }
        Ok(())
    })
}

/// Same wire order as [`scan_qy`], batching eight adjacent rows per write.
/// A failed band ends the scan before the next source column is read.
pub fn scan_qy_bands<E>(
    frame: &Frame,
    mut write: impl FnMut(usize, &[[u8; HEIGHT / 8]; 8]) -> Result<(), E>,
) -> Result<(), E> {
    debug_assert_eq!((frame.width(), frame.height()), (WIDTH, HEIGHT));
    debug_assert_eq!(frame.format(), PixelFormat::Mono1);

    // Transpose eight columns together. Read each source byte once per
    // plane and keep just eight wire rows (800 bytes) on the stack.
    let (groups, _) = frame.pixels().as_chunks::<{ 8 * STRIDE }>();
    let mut rows = [[0u8; HEIGHT / 8]; 8];
    for column in 0..STRIDE {
        for (i, group) in groups.iter().enumerate() {
            let half = |offset| {
                let at = |n: usize| group[(offset + n) * STRIDE + column];
                let mut v = u32::from_be_bytes([at(0), at(1), at(2), at(3)]);
                // Swap adjacent bits between rows, then pairs two rows
                // apart. Each high/low nibble now holds four vertical pixels.
                let pairs = (v ^ (v >> 7)) & 0x00aa_00aa;
                v ^= pairs ^ (pairs << 7);
                let quads = (v ^ (v >> 14)) & 0x0000_cccc;
                v ^ quads ^ (quads << 14)
            };
            let top = half(0);
            let bottom = half(4);
            let left = (top & 0xf0f0_f0f0) | ((bottom >> 4) & 0x0f0f_0f0f);
            let right = ((top << 4) & 0xf0f0_f0f0) | (bottom & 0x0f0f_0f0f);
            for n in 0..4 {
                rows[n][i] = left.to_be_bytes()[n];
                rows[n + 4][i] = right.to_be_bytes()[n];
            }
        }
        write(column * 8, &rows)?;
    }
    Ok(())
}

fn rows<E>(
    frame: &Frame,
    order: impl Iterator<Item = usize>,
    mut write: impl FnMut(usize, &[u8]) -> Result<(), E>,
) -> Result<(), E> {
    debug_assert_eq!((frame.width(), frame.height()), (WIDTH, HEIGHT));
    debug_assert_eq!(frame.format(), PixelFormat::Mono1);

    // Eight portrait rows supply one native byte. Pack the top pixel into
    // the low bit and send the bottom group first.
    let (groups, _) = frame.pixels().as_chunks::<{ 8 * STRIDE }>();
    let mut row = [0u8; HEIGHT / 8];
    for x in order {
        let column = x / 8;
        let shift = 7 - x % 8;
        for (i, group) in groups.iter().enumerate() {
            let mut packed = 0;
            for bit in 0..8 {
                packed |= ((group[bit * STRIDE + column] >> shift) & 1) << bit;
            }
            row[HEIGHT / 8 - 1 - i] = packed;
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
    fn qy_matches_every_source_pixel_and_stops_at_the_failed_row() {
        let mut frame = white();
        let mut seed: u32 = 37;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                frame.set_gray(x, y, if seed >> 31 == 0 { 0 } else { 255 });
            }
        }
        let mut calls = 0;
        scan_qy::<()>(&frame, |x, row| {
            assert_eq!(x, calls);
            calls += 1;
            for y in 0..HEIGHT {
                let white = row[y / 8] & (0x80 >> (y % 8)) != 0;
                assert_eq!(white, frame.gray_at(x, y) == 255, "{x},{y}");
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, WIDTH);
        for fail in [0, 7, 8, 259, 479] {
            let mut calls = 0;
            assert_eq!(
                scan_qy(&frame, |x, _| {
                    calls += 1;
                    if x == fail { Err(x) } else { Ok(()) }
                }),
                Err(fail)
            );
            assert_eq!(calls, fail + 1);
        }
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
    fn bottom_up_preserves_every_native_pixel_and_stops_on_error() {
        let frame = crate::render_sample(|_| {}).unwrap();
        let mut remaining = WIDTH;
        scan_reversed::<()>(&frame, |y, row| {
            remaining -= 1;
            assert_eq!(y, remaining);
            assert_eq!(row.len(), HEIGHT / 8);
            for x in 0..HEIGHT {
                let white = row[x / 8] & (0x80 >> (x % 8)) != 0;
                assert_eq!(white, frame.gray_at(y, HEIGHT - 1 - x) == 255);
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(remaining, 0);
        let mut count = 0;
        let result = scan_reversed(&frame, |y, _| {
            count += 1;
            if y == 240 { Err(y) } else { Ok(()) }
        });
        assert_eq!(result, Err(240));
        assert_eq!(count, 240);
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

#[cfg(test)]
mod transactions;
