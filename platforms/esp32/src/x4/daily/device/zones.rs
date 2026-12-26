//! One device preference shared by all books, independent of network profiles.
use super::{Frame, Item, Page, Panel, Result, TapZones, fat, fs, io, profile};
use std::path::{Path, PathBuf};

const FILE: &str = "x4zones.txt";
const CHOICES: [(TapZones, &str, &str); 3] = [
    (TapZones::Normal, "Left back, right next", "v1 normal\n"),
    (TapZones::Reversed, "Left next, right back", "v1 reversed\n"),
    (TapZones::BothForward, "Both edges next", "v1 forward\n"),
];

fn decode(line: &str) -> Option<TapZones> {
    CHOICES.iter().find(|c| c.2 == line).map(|c| c.0)
}

fn record(root: &Path, writing: bool) -> io::Result<PathBuf> {
    let dir = root.join("Sinopia");
    if !profile::inspect(&dir, true, writing)? && writing {
        fs::create_dir(&dir)?;
    }
    let path = dir.join(FILE);
    // Host cards may contain links or special files that FAT cannot represent.
    #[cfg(not(target_os = "espidf"))]
    {
        profile::inspect(&path, false, writing)?;
        profile::inspect(&path.with_extension("bak"), false, writing)?;
        if writing {
            profile::inspect(&path.with_extension("new"), false, true)?;
        }
    }
    Ok(path)
}

pub(super) fn load(root: &Path) -> io::Result<TapZones> {
    Ok(fat::load(&record(root, false)?, decode)?.unwrap_or_default())
}

pub(super) fn save(root: &Path, zones: TapZones) -> io::Result<()> {
    let value = CHOICES
        .iter()
        .find(|c| c.0 == zones)
        .ok_or(io::ErrorKind::InvalidInput)?
        .2;
    fat::save(&record(root, true)?, value, decode)
}

pub(super) fn menu(active: TapZones) -> Result<Panel> {
    let mut menu = Panel::new(Page::Zones)?;
    for (choice, label, _) in CHOICES {
        menu.add(Item::Zone(choice), label)?;
        if choice == active {
            menu.focus = menu.rows.len() - 1;
            let title = &mut menu.rows[menu.focus].1;
            let suffix = " (on)";
            title.try_reserve_exact(suffix.len())?;
            title.push_str(suffix);
        }
    }
    Ok(menu)
}

// A seventh standard row would overlap Back. Fit this button between
// the last account (ends at 615) and Back (starts at 692) on every host.
const X: core::ops::Range<usize> = 24..456;
const Y: core::ops::Range<usize> = 624..684;
pub(super) const CENTER: usize = (Y.start + Y.end) / 2;

pub(super) fn contains(x: u16, y: u16) -> bool {
    X.contains(&usize::from(x)) && Y.contains(&usize::from(y))
}

pub(super) fn outline(frame: &mut Frame, focused: bool) {
    if focused {
        for y in Y {
            for x in X {
                frame.set_gray(x, y, 255 - frame.gray_at(x, y));
            }
        }
        return;
    }
    for x in X {
        for y in [Y.start, Y.start + 1, Y.end - 2, Y.end - 1] {
            frame.set_gray(x, y, 0);
        }
    }
    for y in Y {
        for x in [X.start, X.start + 1, X.end - 2, X.end - 1] {
            frame.set_gray(x, y, 0);
        }
    }
}
