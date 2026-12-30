//! Fixed X4 portrait geometry for OPDS. Catalog art uses the same typeset
//! jacket as a missing Library cover and never starts another request.
use super::{Browser, Mode, NEXT_PAGE, PREV, ROWS, Result, Screen, Target};
use crate::x4::UI_FONT;
use alloc::format;
use sinopia_core::controls::bookshelf::Labels;

const TOP: usize = 84;
const HEIGHT: usize = 122;
const FOOTER: usize = TOP + ROWS * HEIGHT;

#[derive(Clone, Copy)]
pub(super) struct Rect(usize, usize, usize, usize);

impl Rect {
    pub(super) fn contains(self, x: u16, y: u16) -> bool {
        (self.0..self.0 + self.2).contains(&usize::from(x))
            && (self.1..self.1 + self.3).contains(&usize::from(y))
    }

    fn outline(self, page: &mut Screen<'_>) {
        let Self(x, y, w, h) = self;
        for top in [y, y + h - 2] {
            page.bar(x, top, w, 2);
        }
        for left in [x, x + w - 2] {
            page.bar(left, y, 2, h);
        }
    }

    fn button(self, page: &mut Screen<'_>, font: &Labels<'_>, text: &str, selected: bool) {
        let Self(x, y, w, h) = self;
        font.line(page.frame, 26., text, x + 6..x + w - 6, y + h / 2, true);
        self.outline(page);
        if selected {
            Rect(x + 5, y + 5, w - 10, h - 10).outline(page);
        }
    }
}

impl Browser {
    // Keep both affirmative actions below the last row. A repeated tap on
    // a book cannot confirm it. If Open fails it cannot become Download.
    pub(super) fn area(&self, target: Target) -> Rect {
        match target {
            Target::Cancel => Rect(24, 14, 112, 56),
            PREV => Rect(24, 714, 132, 62),
            NEXT_PAGE => Rect(324, 714, 132, 62),
            Target::Row(i) => Rect(24, TOP + i * HEIGHT, 432, HEIGHT),
            Target::Confirm => {
                let known =
                    matches!(self.mode, Mode::Confirm(i) if self.local[i-self.top].is_some());
                Rect(24, 710, if known { 166 } else { 432 }, 66)
            }
            Target::Reader => Rect(208, 710, 248, 66),
            _ => unreachable!("not a catalog control"),
        }
    }

    pub(super) fn draw_list(&self, page: &mut Screen<'_>, current: Target) -> Result<()> {
        let font = Labels::new(sinopia_fonts::SANS)?;
        let book = Labels::new(UI_FONT)?;
        let back = if self.history.has_parent() {
            "Back"
        } else {
            "Home"
        };
        self.area(Target::Cancel)
            .button(page, &font, back, current == Target::Cancel);
        if self.entries.is_empty() {
            return page.center(320, 29, "Empty catalog");
        }
        let count = self.entries.len();
        font.line(
            page.frame,
            22.,
            &format!("{count} {}", if count == 1 { "item" } else { "items" }),
            340..458,
            43,
            true,
        );
        for (i, entry) in self.entries.iter().skip(self.top).take(ROWS).enumerate() {
            let target = Target::Row(i);
            let Rect(x, y, width, height) = self.area(target);
            let cy = y + height / 2;
            if current == target {
                page.bar(x - 10, y + 8, 5, height - 16);
            }
            if i > 0 {
                page.bar(x, y, width, 1);
            }
            if entry.epub {
                book.jacket(page.frame, 26, cy - 44, &entry.title);
                let has_author = !entry.author.is_empty();
                let title_y = if has_author { cy - 16 } else { cy };
                let cut = book.fit(29., &entry.title, 232);
                let single = cut == entry.title.len();
                if single {
                    book.line(page.frame, 29., &entry.title, 96..328, title_y, false);
                } else {
                    let cut = book.fit(26., &entry.title, 232);
                    book.line(
                        page.frame,
                        26.,
                        entry.title[..cut].trim_end(),
                        96..328,
                        title_y - 14,
                        false,
                    );
                    book.line(
                        page.frame,
                        26.,
                        entry.title[cut..].trim_start(),
                        96..328,
                        title_y + 14,
                        false,
                    );
                }
                if has_author {
                    font.line(
                        page.frame,
                        23.,
                        &entry.author,
                        96..328,
                        cy + if single { 17 } else { 30 },
                        false,
                    );
                }
                if self.local[i].is_some() {
                    font.line(page.frame, 23., "In Library", 336..456, cy, true);
                } else {
                    Rect(346, cy - 26, 110, 52).button(page, &font, "+ Add", false);
                }
            } else {
                // Subsections and advertised next-feed links lead to another
                // list. Their hit area is the entire row, like a book.
                Rect(30, cy - 14, 48, 34).outline(page);
                Rect(30, cy - 21, 21, 9).outline(page);
                font.line(page.frame, 29., &entry.title, 96..407, cy, false);
                for dy in 0..13 {
                    page.bar(442 - dy, cy - dy, 4, 1);
                    page.bar(442 - dy, cy + dy, 4, 1);
                }
            }
        }
        page.rule(FOOTER);
        let pages = self.page().pages;
        if pages > 1 {
            if self.page().previous().is_some() {
                self.area(PREV).button(page, &font, "Prev", current == PREV);
            }
            if self.page().next().is_some() {
                self.area(NEXT_PAGE)
                    .button(page, &font, "Next", current == NEXT_PAGE);
            }
            font.line(
                page.frame,
                25.,
                &format!("{} / {pages}", self.page().number),
                160..320,
                745,
                true,
            );
        }
        Ok(())
    }

    pub(super) fn draw_book(
        &self,
        page: &mut Screen<'_>,
        current: Target,
        index: usize,
    ) -> Result<()> {
        let font = Labels::new(sinopia_fonts::SANS)?;
        let book = Labels::new(UI_FONT)?;
        let entry = &self.entries[index];
        let known = self.local[index - self.top].is_some();
        let missing = matches!(self.mode, Mode::Missing(_));
        self.area(Target::Cancel)
            .button(page, &font, "Cancel", current == Target::Cancel);
        // Keep the same typographic cover at detail scale. Avoid reading a
        // book, allocating an image buffer or fetching remote artwork here.
        Rect(168, 135, 144, 220).outline(page);
        page.bar(170, 135, 7, 220);
        for y in [170, 320] {
            page.bar(196, y, 96, 2);
        }
        let mut rest = entry.title.as_str();
        for y in [210, 245, 280] {
            let cut = if y == 280 {
                rest.len()
            } else {
                book.fit(30., rest, 120)
            };
            book.line(page.frame, 30., rest[..cut].trim_end(), 184..304, y, true);
            rest = rest[cut..].trim_start();
            if rest.is_empty() {
                break;
            }
        }
        let mut rest = entry.title.as_str();
        let mut title_y = 415;
        for y in [415, 456, 497] {
            let cut = if y == 497 {
                rest.len()
            } else {
                book.fit(36., rest, 408)
            };
            book.line(page.frame, 36., rest[..cut].trim_end(), 36..444, y, true);
            title_y = y;
            rest = rest[cut..].trim_start();
            if rest.is_empty() {
                break;
            }
        }
        if !entry.author.is_empty() {
            font.line(page.frame, 27., &entry.author, 36..444, title_y + 45, true);
        }
        if missing {
            font.line(
                page.frame,
                27.,
                "Local copy unavailable",
                24..456,
                621,
                true,
            );
        } else {
            if known {
                font.line(page.frame, 27., "In Library", 24..456, 621, true);
            }
            self.area(Target::Confirm).button(
                page,
                &font,
                if known { "Open" } else { "Add to Library" },
                current == Target::Confirm,
            );
        }
        if known || missing {
            self.area(Target::Reader).button(
                page,
                &font,
                "Download again",
                current == Target::Reader,
            );
        }
        Ok(())
    }
}
