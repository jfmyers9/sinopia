//! Paperwhite touch targets use the same logical coordinates as the shelf.
//! Only the confirmation page owns a destructive target.
use super::*;
use crate::filesystem::touch_ui::canvas::{Canvas, Rect};

const ROWS: usize = 6;
const BACK: Rect = Rect(864, 38, 280, 94);
const BOOKMARK: Rect = Rect(56, 163, 534, 102);
const HIGHLIGHT: Rect = Rect(610, 163, 534, 102);
const PREV: Rect = Rect(56, 1465, 285, 94);
const NEXT: Rect = Rect(859, 1465, 285, 94);
const CANCEL: Rect = Rect(80, 978, 500, 106);
const REMOVE: Rect = Rect(620, 978, 500, 106);

fn tab(i: usize) -> Rect {
    Rect(56 + i * 368, 298, 352, 90)
}
fn row(i: usize) -> Rect {
    Rect(56, 408 + i * 167, 1088, 167)
}
fn remove(i: usize) -> Rect {
    Rect(960, row(i).1 + 38, 184, 90)
}

impl Passages {
    pub(super) fn draw_sheet(
        &self,
        screen: &ReaderScreen<'_>,
        frame: &mut Frame,
    ) -> Result<(), TextError> {
        frame.clear();
        let mut c = Canvas::new(frame, screen.reader().body_font())?;
        let reader = screen.reader();
        c.title(63, "Saved passages", 56..845, 84, false);
        c.button(BACK, "Back to book", false);
        if let Some(index) = self.removing {
            let m = &self.entries()[index];
            c.title(
                58,
                if m.end.is_some() {
                    "Remove highlight?"
                } else {
                    "Remove bookmark?"
                },
                80..1120,
                530,
                false,
            );
            c.label(39, &m.chapter_label(reader), 80..1120, 650, false);
            c.lines(43, &m.excerpt, 80..1120, 787);
            c.button(CANCEL, "Cancel", false);
            c.button(REMOVE, "Remove", true);
            return Ok(());
        }
        if self.saved.is_none() {
            c.label(41, "Cannot read saved passages.", 56..1144, 710, true);
            return Ok(());
        }
        let bookmark = if self.bookmark(screen.anchor()).is_some() {
            "Remove bookmark…"
        } else {
            "Bookmark this page"
        };
        c.button(BOOKMARK, bookmark, false);
        c.button(HIGHLIGHT, "Highlight text", false);
        let counts = Filter::counts(self.entries());
        for (i, filter) in Filter::TABS.into_iter().enumerate() {
            c.button(
                tab(i),
                &format!("{}  {}", filter.label(), counts[i]),
                filter == self.filter,
            );
        }
        let count = counts[self.filter as usize];
        if count == 0 {
            c.title(48, self.filter.empty(), 56..1144, 782, true);
            c.label(
                36,
                "Use the actions above to save a place or a quote.",
                56..1144,
                870,
                true,
            );
        }
        for (i, (_, m)) in self
            .filter
            .page(self.entries(), self.page, ROWS)
            .enumerate()
        {
            let y = row(i).1;
            c.label(
                32,
                &format!("{}   ·   {}", m.kind(), m.chapter_label(reader)),
                60..925,
                y + 33,
                false,
            );
            c.lines(39, &m.excerpt, 60..925, y + 102);
            c.button(remove(i), "Remove…", false);
            c.fill(Rect(56, y + 165, 1088, 2), 0);
        }
        let pages = count.div_ceil(ROWS);
        if self.page > 0 {
            c.button(PREV, "Previous", false);
        }
        if self.page + 1 < pages {
            c.button(NEXT, "Next", false);
        }
        if let Some(msg) = self.message {
            c.label(32, msg, 345..855, 1512, true);
        } else if pages > 1 {
            c.label(
                36,
                &format!("Page {} of {}", self.page + 1, pages),
                345..855,
                1512,
                true,
            );
        } else {
            c.label(
                32,
                &format!(
                    "{} of {} saved",
                    counts[0],
                    sinopia_device::annotations::MAX_MARKS
                ),
                345..855,
                1512,
                true,
            );
        }
        Ok(())
    }

    fn close_sheet(&mut self) -> Change {
        self.focus = None;
        self.removing = None;
        self.message = None;
        Change::Closed
    }

    pub(super) fn sheet_input(
        &mut self,
        input: Event,
        screen: &mut ReaderScreen<'_>,
        frame: &Frame,
    ) -> Change {
        let point = match input {
            Event::Touch(Gesture::Tap(x, y) | Gesture::Hold(x, y)) => Some((
                usize::from(x) * 1200 / frame.width(),
                usize::from(y) * 1600 / frame.height(),
            )),
            _ => None,
        };
        let tap = |r: Rect| {
            matches!(input, Event::Touch(Gesture::Tap(..)))
                && point.is_some_and(|(x, y)| r.contains(x, y))
        };
        if tap(BACK) {
            return self.close_sheet();
        }
        let back = matches!(input, Event::Command(Command::Back));
        if let Some(index) = self.removing {
            if back || tap(CANCEL) {
                self.removing = None;
                return Change::Redraw;
            }
            if !tap(REMOVE) {
                return Change::None;
            }
            self.removing = None;
            if self
                .saved
                .as_mut()
                .is_some_and(|store| store.remove(index).is_ok())
            {
                self.refresh(screen);
                return self.close_sheet();
            }
            self.message = Some("Cannot remove passage");
            return Change::Redraw;
        }
        if back {
            return self.close_sheet();
        }
        if self.saved.is_none() {
            return Change::None;
        }
        if tap(BOOKMARK) || matches!(input, Event::Command(Command::Select)) {
            if let Some(index) = self.bookmark(screen.anchor()) {
                self.removing = Some(index);
            } else if self.toggle(screen).is_some() {
                return self.close_sheet();
            } else {
                self.message = Some("Cannot save bookmark");
            }
            return Change::Redraw;
        }
        if tap(HIGHLIGHT) {
            if self.highlight(screen) == Change::Opened {
                self.focus = None;
            } else {
                self.message = Some("No words on this page");
            }
            return Change::Redraw;
        }
        for (i, filter) in Filter::TABS.into_iter().enumerate() {
            if tap(tab(i)) {
                self.filter = filter;
                self.page = 0;
                self.message = None;
                return Change::Redraw;
            }
        }
        if tap(NEXT)
            || matches!(
                input,
                Event::Touch(Gesture::Swipe(Direction::Left | Direction::Up))
                    | Event::Command(Command::Down | Command::Right)
            )
        {
            if (self.page + 1) * ROWS >= self.filter.rows(self.entries()).count() {
                return Change::None;
            }
            self.page += 1;
        } else if tap(PREV)
            || matches!(
                input,
                Event::Touch(Gesture::Swipe(Direction::Right | Direction::Down))
                    | Event::Command(Command::Up | Command::Left)
            )
        {
            if self.page == 0 {
                return Change::None;
            }
            self.page -= 1;
        } else {
            let Some((x, y)) = point else {
                return Change::None;
            };
            let Some(i) = (0..ROWS).find(|i| row(*i).contains(x, y)) else {
                return Change::None;
            };
            let Some((index, _)) = self.filter.page(self.entries(), self.page, ROWS).nth(i) else {
                return Change::None;
            };
            if tap(remove(i)) || matches!(input, Event::Touch(Gesture::Hold(..))) {
                self.removing = Some(index);
            } else if x < remove(i).0 {
                return self.jump(screen, index);
            } else {
                return Change::None;
            }
        }
        self.message = None;
        Change::Redraw
    }
}
