//! Run the filesystem adapters with a host display and a virtual card.
mod card;
mod kindle;
mod sd;
mod window;

use sinopia_core::Display;
use std::{io, path::Path};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Device {
    X4Pro,
    Waveshare,
    Pw5,
    Pw6,
}

impl Device {
    pub fn name(self) -> &'static str {
        match self {
            Self::X4Pro => "x4-pro",
            Self::Waveshare => "waveshare",
            Self::Pw5 => "pw5",
            Self::Pw6 => "pw6",
        }
    }

    pub fn is_kindle(self) -> bool {
        matches!(self, Self::Pw5 | Self::Pw6)
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Select,
    Back,
    Menu,
}

pub fn run(
    device: Device,
    root: &Path,
    display: &mut impl Display<Error = io::Error>,
    keys: impl Iterator<Item = Key>,
) -> io::Result<()> {
    if device.is_kindle() {
        kindle::run(device, root, display, keys)
    } else {
        sd::run(device, root, display, keys)
    }
}

fn main() -> io::Result<()> {
    let root = std::path::PathBuf::from("target/simulator/x4-pro");
    card::prepare(&root, None)?;
    window::open(Device::X4Pro, root, std::time::Duration::ZERO)
}
