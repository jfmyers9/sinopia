//! Persist only display options. Never store a book path, collection or cursor.
use super::{Browser, Preference, views::Order};
use crate::x4::preference_path;
use sinopia_storage::fat;
use std::{io, path::Path};

const FILE: &str = "x4view.txt";
const OPTIONS: [(Order, bool, &str); 6] = [
    (Order::Card, false, "v1 list card\n"),
    (Order::Card, true, "v1 grid card\n"),
    (Order::Ascending, false, "v1 list az\n"),
    (Order::Ascending, true, "v1 grid az\n"),
    (Order::Descending, false, "v1 list za\n"),
    (Order::Descending, true, "v1 grid za\n"),
];

fn decode(line: &str) -> Option<Preference> {
    OPTIONS
        .iter()
        .find(|entry| entry.2 == line)
        .map(|&(order, grid, _)| Preference { order, grid })
}

impl Preference {
    pub(super) fn load(root: &Path) -> Self {
        preference_path(root, FILE, false)
            .and_then(|path| fat::load(&path, decode))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub(super) fn save(self, root: &Path) -> io::Result<()> {
        let path = preference_path(root, FILE, true)?;
        let line = OPTIONS
            .iter()
            .find(|entry| (entry.0, entry.1) == (self.order, self.grid))
            .ok_or(io::ErrorKind::InvalidInput)?
            .2;
        fat::save(&path, line, decode)
    }
}

impl Browser {
    pub(super) fn preference(&self) -> Preference {
        Preference {
            order: self.views.order,
            grid: self.grid.is_some(),
        }
    }
}
