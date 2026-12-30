//! Persist only display options. Never store a book path, collection or cursor.
use super::{Browser, Current, Preference, Session, views::Order};
use crate::x4::preference_path;
use sinopia_core::Frame;
use sinopia_storage::fat;
use std::{io, path::Path};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Layout {
    #[default]
    List,
    Grid,
    Compact,
}

impl Layout {
    pub(super) const ALL: [Self; 3] = [Self::List, Self::Grid, Self::Compact];
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::List => "Cover list",
            Self::Grid => "Cover grid",
            Self::Compact => "Compact list",
        }
    }
    pub(super) fn size(self) -> usize {
        match self {
            Self::List => 5,
            Self::Grid => 4,
            Self::Compact => 8,
        }
    }
}

const FILE: &str = "x4view.txt";
const OPTIONS: [(Order, Layout, &str); 9] = [
    (Order::Native, Layout::List, "v1 list card\n"),
    (Order::Native, Layout::Grid, "v1 grid card\n"),
    (Order::Native, Layout::Compact, "v1 compact card\n"),
    (Order::Ascending, Layout::List, "v1 list az\n"),
    (Order::Ascending, Layout::Grid, "v1 grid az\n"),
    (Order::Ascending, Layout::Compact, "v1 compact az\n"),
    (Order::Descending, Layout::List, "v1 list za\n"),
    (Order::Descending, Layout::Grid, "v1 grid za\n"),
    (Order::Descending, Layout::Compact, "v1 compact za\n"),
];

fn decode(line: &str) -> Option<Preference> {
    OPTIONS
        .iter()
        .find(|entry| entry.2 == line)
        .map(|&(order, layout, _)| Preference { order, layout })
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
            .find(|entry| (entry.0, entry.1) == (self.order, self.layout))
            .ok_or(io::ErrorKind::InvalidInput)?
            .2;
        fat::save(&path, line, decode)
    }
}

impl Browser {
    pub(super) fn preference(&self) -> Preference {
        Preference {
            order: self.views.order,
            layout: self.layout,
        }
    }
}

impl Session<'_> {
    /// Read the same display preference used when opening the Library.
    pub fn library_layout(&mut self) -> &'static str {
        self.library_view
            .get_or_insert_with(|| {
                self.card
                    .as_ref()
                    .map(|card| Preference::load(card.root))
                    .unwrap_or_default()
            })
            .layout
            .label()
    }

    /// Apply a Settings choice without touching the reader's saved position.
    /// A suspended shelf must be re-windowed before its frame is exposed.
    pub fn set_library_layout(&mut self, layout: &str, frame: &mut Frame) -> io::Result<()> {
        let layout = Layout::ALL
            .into_iter()
            .find(|l| l.label() == layout)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let card = self.card.as_ref().ok_or(io::ErrorKind::NotFound)?;
        let mut pref = *self
            .library_view
            .get_or_insert_with(|| Preference::load(card.root));
        if pref.layout == layout && self.browser.as_ref().is_none_or(|b| b.layout == layout) {
            return Ok(());
        }
        pref.layout = layout;
        if let Some(browser) = &mut self.browser {
            if (frame.width(), frame.height()) != (480, 800) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let current = Current {
                path: self.path.as_deref(),
                id: self.screen.reader().book_id(),
                progress: self.screen.reader().progress().book_permille,
            };
            browser.change_layout(layout, card, current, || pref.save(card.root))?;
            // A suspended Book actions panel owns a row in the old window.
            // Close it without activating the stale selection.
            browser.views.close();
            browser.details = None;
            if let Some(shelf) = &mut browser.shelf {
                browser
                    .actions
                    .command(sinopia_core::controls::Command::Back, shelf);
            }
            let labels = super::ShelfLabels {
                daily: true,
                browse: "",
                ..crate::x4::SHELF_LABELS
            };
            browser
                .render_portrait(frame, &labels, None)
                .map_err(io::Error::other)?;
        } else {
            pref.save(card.root)?;
        }
        self.library_view = Some(pref);
        Ok(())
    }
}
