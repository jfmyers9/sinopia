use alloc::vec::Vec;
use core::fmt;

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

/// Tightly packed Gray8, top row first. Black is 0 and white is 255.
#[derive(Debug)]
pub struct Frame {
    width: u16,
    height: u16,
    pixels: Vec<u8>,
}

impl Frame {
    /// The budget covers the pixel payload only. Check it before allocating.
    pub fn new(width: u16, height: u16, budget: usize) -> Result<Self, FrameError> {
        if width == 0 || height == 0 {
            return Err(FrameError::Empty);
        }
        let required = usize::from(width)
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
            pixels,
        })
    }

    pub fn width(&self) -> usize {
        self.width.into()
    }

    pub fn height(&self) -> usize {
        self.height.into()
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    // Outlines can extend past their layout box (e.g. negative side bearings).
    pub(crate) fn blend_black(&mut self, x: i32, y: i32, coverage: f32) {
        if (x as usize) < self.width() && (y as usize) < self.height() {
            let i = y as usize * self.width() + x as usize;
            self.pixels[i] = (self.pixels[i] as f32 * (1.0 - coverage) + 0.5) as u8;
        }
    }

    pub fn rows_mut(&mut self) -> impl Iterator<Item = &mut [u8]> {
        let stride = self.width();
        self.pixels.chunks_exact_mut(stride)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn rows_are_contiguous_without_padding() {
        let mut frame = Frame::new(3, 2, 6).unwrap();
        frame.rows_mut().nth(1).unwrap()[0] = 0;
        assert_eq!(frame.pixels(), &[255, 255, 255, 0, 255, 255]);
    }
}
