//! Presentation preferences are independent of book typography and panel exports.
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

const FILE: &str = "appearance-v1";
const MAX_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Theme {
    #[default]
    System,
    Paper,
    Sepia,
    Dark,
}

impl Theme {
    /// Index by the original gray value. Preserve all antialiasing levels
    /// without changing the renderer's frame, hit testing or saved positions.
    pub fn palette(self, system_dark: bool) -> [u32; 256] {
        let (ink, paper): (u32, u32) = match (self, system_dark) {
            (Self::Sepia, _) => (0x403227, 0xf4e6cb),
            (Self::Dark, _) | (Self::System, true) => (0xe3e1db, 0x202225),
            (Self::Paper, _) | (Self::System, false) => (0x24221f, 0xfcfbf7),
        };
        std::array::from_fn(|gray| {
            let gray = gray as u32;
            let mix = |shift: u32| {
                let a = (ink >> shift) & 255;
                let b = (paper >> shift) & 255;
                (a * (255 - gray) + b * gray + 127) / 255
            };
            (mix(16) << 16) | (mix(8) << 8) | mix(0)
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Width {
    Narrow,
    #[default]
    Medium,
    Wide,
    Full,
}

impl Width {
    /// Maximum page width, including the reader's own margins, in logical points.
    pub fn points(self) -> Option<u16> {
        match self {
            Self::Narrow => Some(560),
            Self::Medium => Some(760),
            Self::Wide => Some(960),
            Self::Full => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Preferences {
    pub theme: Theme,
    pub width: Width,
    pub toolbar: bool,
    pub footer: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            width: Width::Medium,
            toolbar: true,
            footer: true,
        }
    }
}

impl Preferences {
    pub fn load(dir: Option<&Path>) -> Self {
        dir.and_then(Self::read).unwrap_or_default()
    }

    fn read(dir: &Path) -> Option<Self> {
        let mut record = String::new();
        File::open(dir.join(FILE))
            .ok()?
            .take(MAX_BYTES as u64 + 1)
            .read_to_string(&mut record)
            .ok()?;
        if record.len() > MAX_BYTES {
            return None;
        }
        let mut fields = record.split_ascii_whitespace();
        let theme = match fields.next()? {
            "system" => Theme::System,
            "paper" => Theme::Paper,
            "sepia" => Theme::Sepia,
            "dark" => Theme::Dark,
            _ => return None,
        };
        let width = match fields.next()? {
            "narrow" => Width::Narrow,
            "medium" => Width::Medium,
            "wide" => Width::Wide,
            "full" => Width::Full,
            _ => return None,
        };
        let toolbar = fields.next()?.parse().ok()?;
        let footer = fields.next()?.parse().ok()?;
        fields.next().is_none().then_some(Self {
            theme,
            width,
            toolbar,
            footer,
        })
    }

    /// Like the library record, publish only after the new file is complete.
    pub fn save(&self, dir: Option<&Path>) -> io::Result<()> {
        let Some(dir) = dir else {
            return Ok(());
        };
        let theme = match self.theme {
            Theme::System => "system",
            Theme::Paper => "paper",
            Theme::Sepia => "sepia",
            Theme::Dark => "dark",
        };
        let width = match self.width {
            Width::Narrow => "narrow",
            Width::Medium => "medium",
            Width::Wide => "wide",
            Width::Full => "full",
        };
        fs::create_dir_all(dir)?;
        let staged = dir.join(format!(".{FILE}-{}.tmp", std::process::id()));
        let mut file = File::create_new(&staged)?;
        let result = (|| {
            writeln!(file, "{theme} {width} {} {}", self.toolbar, self.footer)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&staged, dir.join(FILE))
        })();
        if result.is_err() {
            let _ = fs::remove_file(staged);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_tracks_appearance_and_explicit_themes_keep_ink_contrast() {
        assert_eq!(Theme::System.palette(false), Theme::Paper.palette(false));
        assert_eq!(Theme::System.palette(true), Theme::Dark.palette(true));
        for theme in [Theme::Paper, Theme::Sepia, Theme::Dark] {
            let colors = theme.palette(false);
            assert_eq!(colors, theme.palette(true));
            for shift in [0, 8, 16] {
                let channels = colors.map(|c| (c >> shift) & 255);
                assert!(channels[0].abs_diff(channels[255]) > 150);
                if theme == Theme::Dark {
                    assert!(channels.windows(2).all(|p| p[0] >= p[1]));
                } else {
                    assert!(channels.is_sorted());
                }
            }
        }
    }

    #[test]
    fn default_width_leaves_room_to_increase_or_decrease() {
        assert!(Width::Narrow.points() < Width::default().points());
        assert!(Width::default().points() < Width::Wide.points());
        assert_eq!(Width::Full.points(), None);
    }

    #[test]
    fn round_trip_and_failed_write_preserve_committed_preferences() {
        let root = std::env::temp_dir().join(format!("sinopia-appearance-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let settings = root.join("settings");
        let dir = Some(settings.as_path());
        let default = Preferences::default();
        assert_eq!(Preferences::load(None), default);
        default.save(None).unwrap();
        assert_eq!(Preferences::load(dir), default);
        assert!(!settings.exists());
        for (theme, width) in [
            (Theme::System, Width::Medium),
            (Theme::Paper, Width::Full),
            (Theme::Sepia, Width::Wide),
            (Theme::Dark, Width::Narrow),
        ] {
            let prefs = Preferences {
                theme,
                width,
                toolbar: theme == Theme::Sepia,
                footer: width == Width::Full,
            };
            prefs.save(dir).unwrap();
            assert_eq!(Preferences::load(dir), prefs);
        }
        let staged = settings.join(format!(".{FILE}-{}.tmp", std::process::id()));
        fs::write(&staged, "interrupted").unwrap();
        assert!(default.save(dir).is_err());
        assert_eq!(Preferences::load(dir).theme, Theme::Dark);
        assert_eq!(fs::read_to_string(staged).unwrap(), "interrupted");
        for bad in [
            "dark narrow false",
            "dark narrow false true extra",
            "unknown full false true",
            "paper unknown true false",
            "paper narrow false y",
            &format!("sepia wide false true{}", " ".repeat(MAX_BYTES)),
        ] {
            fs::write(settings.join(FILE), bad).unwrap();
            assert_eq!(Preferences::load(dir), default);
        }
        fs::remove_dir_all(root).unwrap();
    }
}
