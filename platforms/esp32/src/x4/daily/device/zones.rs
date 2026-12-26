//! One device preference shared by all books, independent of network profiles.
use super::{Item, Page, Panel, Result, TapZones, fat, io};
use crate::x4::preference_path;
use std::path::Path;

const FILE: &str = "x4zones.txt";
const CHOICES: [(TapZones, &str, &str); 3] = [
    (TapZones::Normal, "Left back, right next", "v1 normal\n"),
    (TapZones::Reversed, "Left next, right back", "v1 reversed\n"),
    (TapZones::BothForward, "Both edges next", "v1 forward\n"),
];

fn decode(line: &str) -> Option<TapZones> {
    CHOICES.iter().find(|c| c.2 == line).map(|c| c.0)
}

pub(super) fn load(root: &Path) -> io::Result<TapZones> {
    Ok(fat::load(&preference_path(root, FILE, false)?, decode)?.unwrap_or_default())
}

pub(super) fn save(root: &Path, zones: TapZones) -> io::Result<()> {
    let value = CHOICES
        .iter()
        .find(|c| c.0 == zones)
        .ok_or(io::ErrorKind::InvalidInput)?
        .2;
    fat::save(&preference_path(root, FILE, true)?, value, decode)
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
