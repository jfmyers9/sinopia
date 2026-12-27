//! Save the last usable frontlight mix separately from its on/off state.
use alloc::format;
use sinopia_storage::fat;
use std::{io, path::Path};

pub const DEFAULT: (u8, u8) = (0, 50);
const FIRST_BRIGHTNESS: u8 = 35;
const FILE: &str = "frontlight.txt";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Setting {
    brightness: u8,
    warmth: u8,
    on: bool,
}

impl Default for Setting {
    fn default() -> Self {
        Self {
            brightness: FIRST_BRIGHTNESS,
            warmth: DEFAULT.1,
            on: false,
        }
    }
}

impl Setting {
    pub(super) fn levels(self) -> (u8, u8) {
        (if self.on { self.brightness } else { 0 }, self.warmth)
    }

    pub(super) fn toggled(self) -> (u8, u8) {
        Self {
            on: !self.on,
            ..self
        }
        .levels()
    }

    pub(super) fn applied(self, brightness: u8, warmth: u8) -> Self {
        Self {
            brightness: if brightness == 0 {
                self.brightness
            } else {
                brightness
            },
            warmth,
            on: brightness != 0,
        }
    }

    pub(super) fn load(root: &Path) -> io::Result<Self> {
        let path = super::preference_path(root, FILE, false)?;
        Ok(fat::load(&path, decode)?.unwrap_or_default())
    }

    pub(super) fn save(self, root: &Path) -> io::Result<()> {
        let Self {
            brightness,
            warmth,
            on,
        } = self;
        let record = if on {
            format!("v1 {brightness} {warmth}\n")
        } else {
            format!("v2 off {brightness} {warmth}\n")
        };
        fat::save(&super::preference_path(root, FILE, true)?, &record, decode)
    }
}

fn decode(line: &str) -> Option<Setting> {
    // A legacy off record has no remembered brightness. Keep its warmth.
    let line = line.strip_suffix('\n')?;
    let (off, pair) = match line.strip_prefix("v2 off ") {
        Some(pair) => (true, pair),
        None => (false, line.strip_prefix("v1 ")?),
    };
    let (level, warmth) = pair.split_once(' ')?;
    let brightness = level.parse::<u8>().ok()?;
    let warmth = warmth.parse::<u8>().ok()?;
    if brightness > 100 || warmth > 100 || (off && brightness == 0) {
        return None;
    }
    let mut setting = Setting::default().applied(brightness, warmth);
    if off {
        setting.on = false;
    }
    Some(setting)
}

pub fn load(root: &Path) -> io::Result<(u8, u8)> {
    Ok(Setting::load(root)?.levels())
}

pub fn save(root: &Path, (level, warmth): (u8, u8)) -> io::Result<()> {
    if level > 100 || warmth > 100 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let previous = if level == 0 {
        Setting::load(root)?
    } else {
        Setting::default()
    };
    previous.applied(level, warmth).save(root)
}
