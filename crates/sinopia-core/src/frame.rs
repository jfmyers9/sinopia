use alloc::vec::Vec;
use core::fmt;

pub(crate) const MONO_INK: f32 = 0.40;

#[derive(Debug, Eq, PartialEq)]
pub enum FrameError {
    Empty,
    OverBudget { required: usize, budget: usize },
    AllocationFailed,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "frame dimensions must be positive"),
            Self::OverBudget { required, budget } => {
                write!(f, "frame needs {required} bytes, budget is {budget}")
            }
            Self::AllocationFailed => write!(f, "could not allocate framebuffer"),
        }
    }
}

impl core::error::Error for FrameError {}

/// In-memory pixel encoding. Rows start on byte boundaries, top row first.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PixelFormat {
    /// One byte per pixel, black 0 and white 255.
    #[default]
    Gray8,
    /// Most significant bit first, black 0 and white 1. Unused low bits are white.
    Mono1,
}

impl PixelFormat {
    fn stride(self, width: usize) -> usize {
        match self {
            Self::Gray8 => width,
            Self::Mono1 => width.div_ceil(8),
        }
    }
}

/// Reusable display surface backed by a single allocation.
#[derive(Debug)]
pub struct Frame {
    width: u16,
    height: u16,
    format: PixelFormat,
    stride: usize,
    pixels: Vec<u8>,
}

impl Frame {
    /// Create a Gray8 frame.
    pub fn new(width: u16, height: u16, budget: usize) -> Result<Self, FrameError> {
        Self::with_format(width, height, PixelFormat::Gray8, budget)
    }

    /// Check the pixel payload against the byte budget before allocating.
    pub fn with_format(
        width: u16,
        height: u16,
        format: PixelFormat,
        budget: usize,
    ) -> Result<Self, FrameError> {
        if width == 0 || height == 0 {
            return Err(FrameError::Empty);
        }
        let stride = format.stride(usize::from(width));
        let required = stride
            .checked_mul(usize::from(height))
            .ok_or(FrameError::AllocationFailed)?;
        if required > budget {
            return Err(FrameError::OverBudget { required, budget });
        }
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(required)
            .map_err(|_| FrameError::AllocationFailed)?;
        pixels.resize(required, 255);
        Ok(Self {
            width,
            height,
            format,
            stride,
            pixels,
        })
    }

    pub fn width(&self) -> usize {
        self.width.into()
    }

    pub fn height(&self) -> usize {
        self.height.into()
    }

    pub fn format(&self) -> PixelFormat {
        self.format
    }

    /// Number of bytes per row, including any final partial byte.
    pub fn stride(&self) -> usize {
        self.stride
    }

    /// Native bytes for direct transfer to a compatible display.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Raw rows in the selected encoding. Preserve white padding in Mono1.
    pub fn rows_mut(&mut self) -> impl Iterator<Item = &mut [u8]> {
        self.pixels.chunks_exact_mut(self.stride)
    }

    /// Fit an opaque Gray8 raster on white, preserving its aspect ratio.
    /// Both the desktop image sender and the e-ink device use this ordered
    /// dither. No allocation or second output surface is required.
    pub fn fit_grayscale(&mut self, gray: &[u8], width: usize, height: usize) -> bool {
        if width == 0
            || height == 0
            || width > u16::MAX as usize
            || height > u16::MAX as usize
            || width.checked_mul(height) != Some(gray.len())
        {
            return false;
        }
        self.clear();
        let (fw, fh) = (self.width(), self.height());
        let w = fw.min((width * fh / height).max(1));
        let h = fh.min((height * fw / width).max(1));
        // Ordered dithering uses no error buffer. Average the source rectangle
        // to preserve narrow lettering on high-resolution covers.
        const BAYER: [[usize; 4]; 4] =
            [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
        for y in 0..h {
            let top = y * height / h;
            let bottom = ((y + 1) * height / h).max(top + 1);
            for x in 0..w {
                let left = x * width / w;
                let right = ((x + 1) * width / w).max(left + 1);
                let mut sum = 0u64;
                for row in top..bottom {
                    for &v in &gray[row * width + left..row * width + right] {
                        sum += u64::from(v);
                    }
                }
                let threshold = BAYER[y % 4][x % 4] * 16 + 8;
                if sum < threshold as u64 * (right - left) as u64 * (bottom - top) as u64 {
                    self.set_gray(x + (fw - w) / 2, y + (fh - h) / 2, 0);
                }
            }
        }
        true
    }

    pub fn clear(&mut self) {
        self.pixels.fill(255);
    }

    /// Sample a pixel as a Gray8 value. Coordinates must be inside the frame.
    pub fn gray_at(&self, x: usize, y: usize) -> u8 {
        assert!(x < self.width() && y < self.height());
        let offset = y * self.stride;
        match self.format {
            PixelFormat::Gray8 => self.pixels[offset + x],
            PixelFormat::Mono1 => {
                let byte = self.pixels[offset + x / 8];
                if byte & (0x80 >> (x % 8)) == 0 {
                    0
                } else {
                    255
                }
            }
        }
    }

    /// Paint a grayscale pixel, using ordered dithering for monochrome artwork.
    /// Coordinates must be inside the frame.
    pub fn set_gray(&mut self, x: usize, y: usize, gray: u8) {
        assert!(x < self.width() && y < self.height());
        match self.format {
            PixelFormat::Gray8 => self.pixels[y * self.stride + x] = gray,
            PixelFormat::Mono1 => {
                const BAYER: [[u8; 4]; 4] =
                    [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
                self.set_bit(x, y, gray > 16 * BAYER[y % 4][x % 4] + 8);
            }
        }
    }

    fn set_bit(&mut self, x: usize, y: usize, white: bool) {
        let byte = &mut self.pixels[y * self.stride + x / 8];
        let mask = 0x80 >> (x % 8);
        if white {
            *byte |= mask;
        } else {
            *byte &= !mask;
        }
    }

    // Outlines can extend past their layout box (e.g. negative side bearings).
    pub(crate) fn blend_black(&mut self, x: i32, y: i32, coverage: f32) {
        let (x, y) = (x as usize, y as usize);
        if x >= self.width() || y >= self.height() {
            return;
        }
        match self.format {
            PixelFormat::Gray8 => {
                let pixel = &mut self.pixels[y * self.stride + x];
                *pixel = (*pixel as f32 * (1.0 - coverage) + 0.5) as u8;
            }
            PixelFormat::Mono1 => {
                // A uniform cutoff keeps stems continuous. Never erase ink
                // when the next outline overlaps an existing glyph.
                if coverage >= MONO_INK {
                    self.set_bit(x, y, false);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_raster_fit_centers_without_stretching_or_leaving_old_ink() {
        let mut frame = Frame::with_format(8, 8, PixelFormat::Mono1, 8).unwrap();
        assert!(frame.fit_grayscale(&[0, 0], 2, 1));
        assert_eq!(frame.pixels(), &[255, 255, 0, 0, 0, 0, 255, 255]);
        assert!(frame.fit_grayscale(&[0, 0], 1, 2));
        assert_eq!(frame.pixels(), &[0xc3; 8]);
        assert!(!frame.fit_grayscale(&[], 0, 0));
        assert!(!frame.fit_grayscale(&[1], usize::MAX, 1));
        assert!(!frame.fit_grayscale(&[1], 1, 2));
        assert_eq!(frame.pixels(), &[0xc3; 8]);
    }

    #[test]
    fn checks_size_before_allocating() {
        assert_eq!(Frame::new(0, 8, 0).unwrap_err(), FrameError::Empty);
        assert_eq!(
            Frame::new(480, 800, 383_999).unwrap_err(),
            FrameError::OverBudget {
                required: 384_000,
                budget: 383_999
            }
        );
        assert!(Frame::new(u16::MAX, u16::MAX, 1).is_err());
    }

    #[test]
    fn mono_budget_includes_padding_on_each_row() {
        let mono = PixelFormat::Mono1;
        let frame = Frame::with_format(480, 800, mono, 48_000).unwrap();
        assert_eq!((frame.stride(), frame.pixels().len()), (60, 48_000));
        assert_eq!(
            Frame::with_format(480, 800, mono, 47_999).unwrap_err(),
            FrameError::OverBudget {
                required: 48_000,
                budget: 47_999
            }
        );
        assert_eq!(
            Frame::with_format(9, 2, mono, 3).unwrap_err(),
            FrameError::OverBudget {
                required: 4,
                budget: 3
            }
        );
        assert_eq!(
            Frame::with_format(0, 1, mono, 0).unwrap_err(),
            FrameError::Empty
        );
        assert_eq!(
            Frame::with_format(u16::MAX, 1, mono, 8192)
                .unwrap()
                .stride(),
            8192
        );
    }

    #[test]
    fn mono_is_msb_first_with_white_padding_and_clipped_ink() {
        let mut frame = Frame::with_format(9, 2, PixelFormat::Mono1, 4).unwrap();
        assert_eq!(frame.pixels(), &[255; 4]);
        for (x, y) in [(-1, 0), (9, 0), (1, -1), (1, 2), (0, 0), (7, 0), (8, 1)] {
            frame.blend_black(x, y, 1.0);
        }
        frame.blend_black(0, 0, 0.1);
        frame.blend_black(1, 0, 0.39);
        frame.blend_black(2, 1, 0.40);
        assert_eq!(frame.pixels(), &[0x7e, 0xff, 0xdf, 0x7f]);
        assert_eq!(frame.gray_at(8, 0), 255);
        assert_eq!(frame.gray_at(8, 1), 0);
        frame.set_gray(7, 0, 255);
        assert_eq!(frame.rows_mut().next().unwrap(), &[0x7f, 0xff]);
        frame.clear();
        assert_eq!(frame.pixels(), &[255; 4]);
    }

    #[test]
    fn rows_are_contiguous_without_padding() {
        let mut frame = Frame::new(3, 2, 6).unwrap();
        frame.rows_mut().nth(1).unwrap()[0] = 0;
        assert_eq!(frame.pixels(), &[255, 255, 255, 0, 255, 255]);
    }
}
