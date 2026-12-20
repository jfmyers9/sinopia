//! Shared rendering and platform contracts. No OS handles, threads or clocks.
#![no_std]

extern crate alloc;

mod calibration;
mod frame;

pub use calibration::Card;
pub use frame::{Frame, FrameError};

/// Logical input after the platform has decoded buttons, keys or touch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Input {
    Previous,
    Next,
}

/// Platforms push input into a view and schedule rendering only on change.
pub trait View {
    /// True if the visible content changed.
    fn handle(&mut self, input: Input) -> bool;
    fn render(&self, frame: &mut Frame);
}

/// A platform owns pixel conversion, transfer and physical refresh policy.
/// After return, the caller may immediately reuse the frame.
pub trait Display {
    type Error;
    fn present(&mut self, frame: &Frame) -> Result<(), Self::Error>;
}
