//! The same bounded geometry drives touch and rendering. Reuse cached
//! metadata. Redrawing a view does not read the card.
use super::{Browser, Card, Current, FONT, Layout, Shelf, ShelfLabels};
use alloc::format;
use sinopia_core::{
    Frame, Input, TextError,
    controls::{Change, PortraitRow, bookshelf::Labels},
};

impl Browser {
    fn can_page(shelf: &Shelf, direction: Input) -> bool {
        !shelf.books().is_empty()
            && match direction {
                Input::Previous => shelf.page_number() > 1,
                Input::Next => shelf.has_next_page(),
            }
    }

    pub(super) fn page(
        &mut self,
        direction: Input,
        card: &Card<'_>,
        current: Current<'_>,
        labels: &ShelfLabels,
    ) -> bool {
        let Some(shelf) = &mut self.shelf else {
            return false;
        };
        if !Self::can_page(shelf, direction) {
            return false;
        }
        let previous = shelf.page_number();
        // Advance once from the window edge, never presenting or opening
        // an intervening row. Roll back temporary focus on a failed scan.
        let focus = shelf.focus();
        shelf.focus_row(match direction {
            Input::Next => shelf.books().len() - 1,
            Input::Previous => 0,
        });
        if matches!(shelf.step(direction), Ok(true)) {
            self.after_navigation(previous, Change::Redraw, card, current)
        } else {
            shelf.focus_row(focus);
            self.message = Some(labels.scan_error);
            true
        }
    }

    pub(super) fn render_portrait(
        &self,
        frame: &mut Frame,
        labels: &ShelfLabels,
        failed_row: Option<usize>,
    ) -> Result<(), TextError> {
        if self.views.active() {
            return self.views.draw(frame, self.layout);
        }
        frame.clear();
        if let Some(details) = &self.details {
            return details.draw(frame, self);
        }
        if self.actions.active() {
            return self.actions.draw(frame, sinopia_fonts::SANS);
        }
        let mut paint = Paint {
            frame,
            title: Labels::new(FONT)?,
            label: Labels::new(sinopia_fonts::SANS)?,
        };
        paint.header(self);
        let Some(shelf) = self.shelf.as_ref().filter(|s| !s.books().is_empty()) else {
            paint.title.line(
                paint.frame,
                36.,
                self.message.unwrap_or(self.views.empty()),
                18..462,
                361,
                true,
            );
            if self.views.collection().is_none() && self.message.is_none() {
                paint
                    .label
                    .line(paint.frame, 27., labels.empty, 18..462, 416, true);
            }
            return Ok(());
        };
        let number = shelf.page_number();
        let page = match shelf.page_count() {
            Some(total) => format!("{number} / {total}"),
            None => format!("Page {number}"),
        };
        let focus = failed_row.unwrap_or(shelf.focus());
        for (i, book) in shelf.books().iter().enumerate() {
            let row = &self.rows[i];
            let labels = PortraitRow {
                title: &book.title,
                author: super::copy_label(shelf, i)
                    .filter(|label| *label != book.title)
                    .unwrap_or(&book.author),
                filename: &row.detail[row.filename_start..],
                status: self.actions.status(i, row.fallback),
            };
            let art = self.grid.as_ref().and_then(|g| g.get(i));
            let slot = self.layout.slot(i);
            if self.layout == Layout::Grid {
                paint.tile(slot, labels, art, focus == i);
            } else {
                paint.row(slot, labels, art, row.progress, focus == i);
            }
        }
        let hint = if failed_row.is_some() {
            labels.open_error
        } else {
            self.message.unwrap_or(labels.browse)
        };
        paint.label.line(paint.frame, 24., hint, 14..466, 710, true);
        paint.bar(12, 724, 456, 2);
        paint
            .label
            .line(paint.frame, 27., &page, 148..332, 764, true);
        for (direction, x, label) in [
            (Input::Previous, 12, "‹ Prev"),
            (Input::Next, 332, "Next ›"),
        ] {
            if Self::can_page(shelf, direction) {
                paint.outline(x, 736, 136, 56);
                paint
                    .label
                    .line(paint.frame, 29., label, x..x + 136, 764, true);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Slot {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Layout {
    fn slot(self, i: usize) -> Slot {
        let cols = if self == Self::Grid { 2 } else { 1 };
        let w = 456 / cols;
        let h = 560 * cols / self.size();
        Slot {
            x: 12 + i % cols * w,
            y: 130 + i / cols * h,
            w,
            h,
        }
    }

    pub(super) fn hit(self, x: u16, y: u16) -> Option<(usize, bool)> {
        let (x, y) = (usize::from(x), usize::from(y));
        (0..self.size()).find_map(|i| {
            let s = self.slot(i);
            if !(s.x..s.x + s.w).contains(&x) || !(s.y..s.y + s.h).contains(&y) {
                return None;
            }
            let more = x >= s.x + s.w - 64 && (self != Self::Grid || y >= s.y + s.h - 56);
            Some((i, more))
        })
    }
}

pub(super) struct Paint<'a> {
    pub(super) frame: &'a mut Frame,
    pub(super) title: Labels<'static>,
    pub(super) label: Labels<'static>,
}

impl Paint<'_> {
    pub(super) fn bar(&mut self, x: usize, y: usize, w: usize, h: usize) {
        for dy in y..y + h {
            for dx in x..x + w {
                self.frame.set_gray(dx, dy, 0);
            }
        }
    }
    pub(super) fn outline(&mut self, x: usize, y: usize, w: usize, h: usize) {
        for i in [x, x + w - 2] {
            self.bar(i, y, 2, h);
        }
        for i in [y, y + h - 2] {
            self.bar(x, i, w, 2);
        }
    }
    fn more(&mut self, right: usize, cy: usize) {
        self.outline(right - 58, cy - 20, 52, 40);
        for dx in [22, 34, 46] {
            self.bar(right - dx, cy - 2, 5, 5);
        }
    }
    fn header(&mut self, b: &Browser) {
        self.outline(10, 6, 100, 52);
        self.label
            .line(self.frame, 27., "‹ Home", 12..108, 32, true);
        self.title
            .line(self.frame, 45., "Library", 112..368, 32, true);
        if b.shelf.is_none() {
            return;
        }
        self.outline(390, 6, 78, 52);
        // Mirror the current layout in the picker button.
        match b.layout {
            Layout::Grid => {
                for x in [414, 431] {
                    for y in [17, 34] {
                        self.outline(x, y, 13, 13);
                    }
                }
            }
            Layout::List => {
                for y in [17, 34] {
                    self.outline(411, y, 10, 13);
                    self.bar(426, y + 2, 21, 3);
                    self.bar(426, y + 9, 16, 2);
                }
            }
            Layout::Compact => {
                for y in [20, 30, 40] {
                    self.bar(411, y, 36, 3);
                }
            }
        }
        for (left, text) in [
            (12, b.views.collection().unwrap_or("All books")),
            (248, b.views.order.title()),
        ] {
            self.outline(left, 70, 220, 56);
            self.label
                .line(self.frame, 27., text, left + 8..left + 178, 98, true);
            for dx in 0usize..21 {
                self.bar(left + 178 + dx, 101 - dx.abs_diff(10), 1, 4);
            }
        }
    }

    fn row(
        &mut self,
        s: Slot,
        row: PortraitRow<'_>,
        cover: Option<&Frame>,
        progress: Option<u16>,
        focus: bool,
    ) {
        let (name, author) = row.labels();
        let compact = s.h == 70;
        let y = s.y;
        self.bar(s.x, y, s.w, 1);
        if focus {
            self.bar(s.x, y + 6, 5, s.h - 12);
        }
        self.more(s.x + s.w, y + s.h / 2);
        let status = if row.status.is_empty() {
            "Unread"
        } else {
            row.status
        };
        let value = progress.map(|p| {
            format!(
                "{}%",
                if p == 1000 {
                    100
                } else {
                    ((p + 5) / 10).min(99)
                }
            )
        });
        let status = if status == "Reading" {
            value.as_deref().unwrap_or(status)
        } else {
            status
        };
        if compact {
            self.title
                .line(self.frame, 31., name, 26..300, y + 20, false);
            self.label
                .line(self.frame, 22., author, 26..300, y + 48, false);
            self.label
                .line(self.frame, 21., status, 300..404, y + 35, true);
            return;
        }
        match cover {
            None => self.title.jacket(self.frame, 26, y + 12, name),
            Some(art) => {
                self.outline(24, y + 10, 60, 92);
                for dy in 0..88 {
                    for dx in 0..56 {
                        self.frame.set_gray(
                            26 + dx,
                            y + 12 + dy,
                            art.gray_at(dx * 144 / 56, dy * 224 / 88),
                        );
                    }
                }
            }
        }
        if self.title.fit(34., name, 300) < name.len() {
            let cut = self.title.fit(27., name, 300);
            self.title.line(
                self.frame,
                27.,
                name[..cut].trim_end(),
                98..398,
                y + 19,
                false,
            );
            self.title.line(
                self.frame,
                27.,
                name[cut..].trim_start(),
                98..398,
                y + 44,
                false,
            );
        } else {
            self.title
                .line(self.frame, 34., name, 98..398, y + 31, false);
        }
        self.label
            .line(self.frame, 23., author, 98..398, y + 68, false);
        let mut start = 98;
        if let Some(p) = progress {
            self.bar(98, y + 93, 134, 1);
            self.bar(98, y + 91, 134 * usize::from(p) / 1000, 5);
            start = 244;
        }
        self.label
            .line(self.frame, 22., status, start..398, y + 93, false);
    }

    fn tile(&mut self, s: Slot, row: PortraitRow<'_>, cover: Option<&Frame>, focus: bool) {
        let (name, author) = row.labels();
        let (x, y) = (s.x + 42, s.y + 7);
        self.jacket(x, y, name, author, cover);
        if focus {
            self.outline(x - 6, y - 6, 156, 236);
        }
        let caption = if row.status == "Unavailable" {
            row.status
        } else if cover.is_some() {
            name
        } else if !row.status.is_empty() {
            row.status
        } else {
            "Unread"
        };
        self.label.line(
            self.frame,
            22.,
            caption,
            s.x + 6..s.x + 162,
            s.y + 257,
            true,
        );
        self.more(s.x + s.w, s.y + 257);
    }

    pub(super) fn jacket(
        &mut self,
        x: usize,
        y: usize,
        name: &str,
        author: &str,
        cover: Option<&Frame>,
    ) {
        if let Some(cover) = cover {
            for dy in 0..224 {
                for dx in 0..144 {
                    self.frame.set_gray(x + dx, y + dy, cover.gray_at(dx, dy));
                }
            }
        } else {
            self.bar(x, y, 6, 224);
            for dy in [30, 192] {
                self.bar(x + 29, y + dy, 86, 2);
            }
            let mut text = name;
            for line in 0..5 {
                let end = if line == 4 {
                    text.len()
                } else {
                    self.title.fit(25., text, 128)
                };
                self.title.line(
                    self.frame,
                    25.,
                    text[..end].trim_end(),
                    x + 11..x + 139,
                    y + 54 + line * 26,
                    true,
                );
                text = text[end..].trim_start();
                if text.is_empty() {
                    break;
                }
            }
            self.label
                .line(self.frame, 18., author, x + 9..x + 139, y + 177, true);
        }
        self.outline(x - 2, y - 2, 148, 228);
    }
}

impl super::Session<'_> {
    /// After a download, rescan a shelf covered by Home into its retained
    /// frame. The host presents it on wake. Do not switch surfaces, interrupt
    /// a modal action or record a new reading event.
    pub fn refresh_shelf(
        &mut self,
        frame: &mut Frame,
        labels: &ShelfLabels,
    ) -> super::Result<bool> {
        if !self.library_open() || self.shelf_actions_open() {
            return Ok(false);
        }
        // A new file can shift later windows. Re-find the focused path even
        // when the retained reader is in a different folder.
        let focus = self
            .shelf()
            .and_then(Shelf::selected)
            .and_then(|book| book.locations.first())
            .cloned();
        // Release the old cursor, metadata and thumbnails before scanning.
        let preference = self
            .browser
            .take()
            .map(|b| b.preference())
            .unwrap_or_default();
        let current = Current {
            path: self.path(),
            id: self.reader().book_id(),
            progress: self.reader().progress().book_permille,
        };
        let browser = Browser::open(
            self.card.as_ref(),
            current,
            focus.as_deref().or(current.path),
            preference,
            labels.portrait(frame),
        );
        self.browser.insert(browser).render(frame, labels, None)?;
        Ok(true)
    }
}
