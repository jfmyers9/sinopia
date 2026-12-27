//! Portrait shelf detail. Selecting Saved passages first opens exactly this
//! file through the same identity-checked path as tapping its Library row.
//! The daily host consumes the shortcut only after a successful presentation.
use super::{
    Browser, Button, Card, Change, Current, Display, Frame, Result, Session, Shelf, ShelfLabels,
    TextError, portrait::Paint,
};
use alloc::{boxed::Box, format, string::String, vec, vec::Vec};
use sinopia_core::{
    Input, ProgressStore,
    controls::{PortraitRow, bookshelf::Labels},
};
use sinopia_device::annotations;
use sinopia_device::shelf::Flag;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Favourite,
    Finished,
    Read,
    Saved,
    Statistics,
    Sync,
    File,
    Back,
}

use Action::*;

const ORDER: [Action; 8] = [
    Favourite, Finished, Read, Saved, Statistics, Sync, File, Back,
];
const ROWS: [Action; 6] = [Read, Finished, Saved, Statistics, Sync, File];

pub(super) struct Details {
    focus: Action,
    info: Option<(&'static str, Vec<String>)>,
    saved: Option<usize>,
    progress: String,
    cover: Option<Frame>,
}

/// Horizontal spans on the right half of a five-pointed star.
fn star() -> impl Iterator<Item = (usize, usize)> {
    (0..34).map(|y| match y {
        0..12 => (0, y / 2),
        12..22 => (0, 18 - (y - 12)),
        22..26 => (0, 9 + (y - 22) / 2),
        _ => ((y - 26) * 3 / 2, 11 + (y - 26) / 3),
    })
}

impl Details {
    fn new(browser: &Browser, card: &Card<'_>, shelf: &Shelf) -> Option<Self> {
        let book = shelf.selected()?;
        let index = shelf.focus();
        let row = &browser.rows[index];
        let saved = book
            .id
            .and_then(|id| annotations::Marks::load(&card.root.join("Sinopia"), id).ok())
            .map(|m| m.entries().len());
        let progress = if let Some(n) = row.progress {
            format!(
                "{}% read",
                if n == 1000 {
                    100
                } else {
                    ((n + 5) / 10).min(99)
                }
            )
        } else if let Some(id) = book.id {
            match card.progress.load(id) {
                Ok(Some(pos)) => pos.chapter.map_or_else(
                    || "Save unavailable".into(),
                    |n| format!("Chapter {}", n.saturating_add(1)),
                ),
                Ok(None) => "Unread".into(),
                Err(_) => "Save unavailable".into(),
            }
        } else {
            "Unavailable".into()
        };
        // The cover and grid layouts already cached the image or a miss.
        let cover = if browser.grid.is_none() && book.id.is_some() {
            crate::x4::daily::cover::thumbnail(&book.locations[0])
        } else {
            None
        };
        Some(Self {
            focus: Favourite,
            info: None,
            saved,
            progress,
            cover,
        })
    }

    pub(super) fn tap(&mut self, x: u16, y: u16) -> bool {
        let action = match (x, y) {
            (12..132, 10..66) => Back,
            _ if self.info.is_some() => return false,
            (358..468, 10..66) => Favourite,
            (24..456, 334..778) if (y - 334) % 74 < 62 => ROWS[usize::from((y - 334) / 74)],
            _ => return false,
        };
        self.focus = action;
        true
    }

    fn press(&mut self, button: Button) -> Option<Action> {
        match button {
            Button::HoldMiddle | Button::Tools => Some(Back),
            Button::Middle if self.info.is_some() => Some(Back),
            Button::Middle => Some(self.focus),
            Button::Page(dir) => {
                if self.info.is_none() {
                    let i = ORDER
                        .iter()
                        .position(|a| *a == self.focus)
                        .unwrap_or_default();
                    self.focus = ORDER[match dir {
                        Input::Previous => (i + 7) % 8,
                        Input::Next => (i + 1) % 8,
                    }];
                }
                None
            }
        }
    }

    pub(super) fn draw(
        &self,
        frame: &mut Frame,
        browser: &Browser,
    ) -> core::result::Result<(), TextError> {
        let Some(shelf) = &browser.shelf else {
            return Ok(());
        };
        let Some(book) = shelf.selected() else {
            return Ok(());
        };
        let mut p = Paint {
            frame,
            title: Labels::new(sinopia_fonts::SERIF)?,
            label: Labels::new(sinopia_fonts::SANS)?,
        };
        let i = shelf.focus();
        let row = &browser.rows[i];
        let labels = PortraitRow {
            title: &book.title,
            author: &book.author,
            filename: &row.detail[row.filename_start..],
            status: row.fallback,
        };
        let (name, author) = labels.labels();
        p.outline(12, 10, 120, 56);
        if self.focus == Back {
            p.outline(16, 14, 112, 48);
        }
        if let Some((heading, lines)) = &self.info {
            p.label.line(p.frame, 27., "‹ Back", 16..128, 38, true);
            p.title.line(p.frame, 38., heading, 148..466, 38, false);
            p.title.line(p.frame, 34., name, 24..456, 130, true);
            p.bar(24, 174, 432, 2);
            for (n, line) in lines.iter().take(10).enumerate() {
                p.label
                    .line(p.frame, 28., line, 24..456, 218 + n * 57, true);
            }
            return Ok(());
        }
        p.label.line(p.frame, 26., "‹ Library", 16..128, 38, true);
        p.title
            .line(p.frame, 36., "Book details", 136..354, 38, true);
        let flags = browser.actions.flags(i).unwrap_or_default();
        p.outline(358, 10, 110, 56);
        if self.focus == Favourite {
            p.outline(362, 14, 102, 48);
        }
        // Outlined and solid stars work without a symbol font on Mono1.
        for (y, (lo, hi)) in star().enumerate() {
            for dx in lo..=hi {
                let edge = |row: usize| star().nth(row).is_none_or(|(l, h)| dx < l || dx > h);
                if flags.favourite
                    || dx + 1 >= hi
                    || (lo > 0 && dx < lo + 2)
                    || edge(y.wrapping_sub(2))
                    || edge(y + 2)
                {
                    for x in [413 - dx, 413 + dx] {
                        p.frame.set_gray(x, 21 + y, 0);
                    }
                }
            }
        }
        let art = browser
            .grid
            .as_ref()
            .and_then(|g| g.get(i))
            .or(self.cover.as_ref());
        p.jacket(26, 88, name, author, art);
        let mut text = name;
        for n in 0..3 {
            let end = if n == 2 {
                text.len()
            } else {
                p.title.fit(34., text, 262)
            };
            p.title.line(
                p.frame,
                34.,
                text[..end].trim_end(),
                192..456,
                113 + n * 36,
                false,
            );
            text = text[end..].trim_start();
            if text.is_empty() {
                break;
            }
        }
        p.label.line(p.frame, 24., author, 192..456, 224, false);
        p.label
            .line(p.frame, 25., &self.progress, 192..456, 266, false);
        if let Some(progress) = row.progress {
            p.bar(192, 294, 260, 2);
            p.bar(192, 291, 260 * usize::from(progress) / 1000, 8);
        }
        for (n, action) in ROWS.into_iter().enumerate() {
            let y = 334 + 74 * n;
            let label = match action {
                Read if row.progress.is_some() || row.fallback.starts_with("Resume") => {
                    "Continue reading"
                }
                Read => "Open book",
                Finished if flags.finished => "Mark as unfinished",
                Finished => "Mark as finished",
                Saved => "Saved passages",
                Statistics => "Reading stats",
                Sync => "Sync info",
                File => "File details",
                _ => unreachable!(),
            };
            p.outline(24, y, 432, 62);
            if self.focus == action {
                p.outline(28, y + 4, 424, 54);
            }
            p.label
                .line(p.frame, 29., label, 42..438, y + 31, action == Read);
            if action == Saved
                && let Some(saved) = self.saved
            {
                p.label
                    .line(p.frame, 25., &format!("{saved}"), 338..399, y + 31, true);
            }
            if matches!(action, Saved | Statistics | Sync | File) {
                p.label.line(p.frame, 35., "›", 402..446, y + 31, true);
            }
        }
        Ok(())
    }
}

impl Session<'_> {
    pub(super) fn details<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        button: Button,
        labels: &ShelfLabels,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        let (Some(browser), Some(card)) = (&mut self.browser, &self.card) else {
            return Ok(Change::None);
        };
        let Some(shelf) = browser.shelf.as_ref() else {
            return Ok(Change::None);
        };
        let Some(book) = shelf.selected() else {
            return Ok(Change::None);
        };
        let index = shelf.focus();
        let page = shelf.page_number();
        if let Some(d) = &mut browser.details {
            let mut close = false;
            match d.press(button) {
                None => {}
                Some(Back) if d.info.take().is_some() => {
                    d.focus = Read;
                }
                Some(Back) => close = true,
                Some(File) => {
                    let path = &book.locations[0];
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let folder = path
                        .parent()
                        .and_then(|p| p.strip_prefix(card.root).ok())
                        .unwrap_or_else(|| std::path::Path::new(""))
                        .to_string_lossy();
                    let mut lines = vec![name.into_owned(), format!("/{folder}")];
                    if let Ok(meta) = path.metadata() {
                        lines.push(format!("{} bytes", meta.len()));
                    }
                    d.info = Some(("File details", lines));
                }
                Some(_) if book.id.is_none() => {
                    d.info = Some(("Book details", vec!["Book unavailable".into()]))
                }
                Some(action @ (Read | Saved)) => {
                    browser.details = None;
                    // Even a repeated failure needs to repaint the shelf
                    // now that it is no longer covered by details.
                    browser.message = None;
                    let change = self.leave_library(frame, display, Some(index), labels)?;
                    self.open_saved = action == Saved && change == Change::Closed;
                    return Ok(change);
                }
                Some(action @ (Favourite | Finished)) => {
                    let flag = if action == Favourite {
                        Flag::Favourite
                    } else {
                        Flag::Finished
                    };
                    match browser.actions.toggle(shelf, flag) {
                        Ok(()) => close = true,
                        Err(error) => d.info = Some(("Book details", vec![error.into()])),
                    }
                }
                Some(Sync) => {
                    d.info = Some(("Sync info", browser.actions.sync_info(book.id.unwrap())))
                }
                Some(Statistics) => {
                    d.info = Some((
                        "Reading stats",
                        browser.actions.statistics(book.id.unwrap()),
                    ))
                }
            }
            if close {
                browser.details = None;
                let current = Current {
                    path: self.path.as_deref(),
                    id: self.screen.reader().book_id(),
                    progress: self.screen.reader().progress().book_permille,
                };
                browser.after_navigation(page, Change::Closed, card, current);
            }
        } else {
            browser.details = Details::new(browser, card, shelf).map(Box::new);
        }
        browser.render(frame, labels, None)?;
        display.present(frame)?;
        Ok(Change::Redraw)
    }
}
