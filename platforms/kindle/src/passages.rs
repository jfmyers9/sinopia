//! A page of saved passages uses at most four excerpts. The on-disk store
//! bounds the whole book at 32 ranges and 96 UTF-8 bytes per excerpt.
use super::{Event, filesystem::touch_ui::INSET};
use alloc::{format, string::String, vec::Vec};
use sinopia_core::{
    Frame, ReadingPosition, TextError,
    controls::{Change, Command, ReaderScreen, draw_list},
    touch::{self, Direction, Gesture},
};
use sinopia_device::annotations::{Mark, Marks, mark};
use std::path::Path;

const PAGE: usize = 4;

#[derive(Default)]
pub(crate) struct Passages {
    saved: Option<Marks>,
    focus: Option<usize>,
    selection: Option<sinopia_core::selection::Selection>,
    page: usize,
    removing: Option<usize>,
    message: Option<&'static str>,
}

impl Passages {
    pub fn load(root: &Path, screen: &mut ReaderScreen<'_>) -> Self {
        let saved = Marks::load(root, screen.reader().book_id()).ok();
        let panel = Self {
            saved,
            ..Self::default()
        };
        panel.refresh(screen);
        panel
    }

    fn refresh(&self, screen: &mut ReaderScreen<'_>) {
        screen.set_highlights(
            self.entries()
                .iter()
                .filter_map(|m| Some((m.start, m.end?)))
                .collect(),
        );
    }

    fn entries(&self) -> &[Mark] {
        self.saved.as_ref().map_or(&[], Marks::entries)
    }

    pub fn bookmark(&self, anchor: ReadingPosition) -> Option<usize> {
        self.entries()
            .iter()
            .position(|m| m.start == anchor && m.end.is_none())
    }

    fn count(&self) -> usize {
        if self.removing.is_some() {
            return 2;
        }
        if self.saved.is_none() {
            return 1;
        }
        2 + (self.entries().len() - self.page * PAGE).min(PAGE)
            + usize::from(self.entries().len() > PAGE)
    }

    pub fn draw(
        &self,
        screen: &ReaderScreen<'_>,
        frame: &mut Frame,
        font: &[u8],
    ) -> Result<bool, TextError> {
        if let Some(sel) = &self.selection {
            let reader = screen.reader();
            let ranges = [sel.range()];
            reader.render_highlights(frame, if sel.anchored() { &ranges } else { &[] });
            let w = frame.width();
            let top = frame.height() - usize::from(INSET);
            let face =
                sinopia_core::controls::bookshelf::Labels::new(sinopia_device::typography::SANS)?;
            for row in frame.rows_mut().skip(top).take(3) {
                row.fill(0);
            }
            face.line(frame, 37., "Cancel", 0..w / 4, top + 59, true);
            let hint = if sel.anchored() {
                "Tap the last word or save"
            } else {
                "Tap the first word"
            };
            face.line(
                frame,
                30.,
                self.message.unwrap_or(hint),
                w / 4..3 * w / 4,
                top + 59,
                true,
            );
            if sel.anchored() {
                face.line(frame, 37., "Save", 3 * w / 4..w, top + 59, true);
                for row in frame.rows_mut().skip(top + 3) {
                    for v in &mut row[3 * w / 4..] {
                        *v = 255 - *v;
                    }
                }
            }
            return Ok(true);
        }
        let Some(focus) = self.focus else {
            return Ok(false);
        };
        screen.render(frame, font)?;
        if self.saved.is_none() {
            draw_list(frame, font, "Cannot read marks", &["Back"], 0)?;
            return Ok(true);
        }
        if let Some(index) = self.removing {
            let mark = &self.entries()[index];
            let action = if mark.end.is_some() {
                "Remove highlight"
            } else {
                "Remove bookmark"
            };
            let label = format!(
                "Chapter {} · {}",
                mark.start.chapter.unwrap_or_default() + 1,
                mark.excerpt
            );
            draw_list(frame, font, &label, &["Cancel", action], focus)?;
            return Ok(true);
        }
        let mut rows = Vec::with_capacity(self.count());
        rows.push(String::from(if self.bookmark(screen.anchor()).is_some() {
            "Remove bookmark"
        } else {
            "Bookmark page"
        }));
        for mark in self.entries().iter().skip(self.page * PAGE).take(PAGE) {
            let kind = if mark.end.is_some() {
                "Highlight"
            } else {
                "Bookmark"
            };
            let chapter = mark.start.chapter.unwrap_or_default() + 1;
            rows.push(format!("{kind} {chapter} · {}", mark.excerpt));
        }
        if self.entries().len() > PAGE {
            rows.push(format!(
                "More · {}/{}",
                self.page + 1,
                self.entries().len().div_ceil(PAGE)
            ));
        }
        rows.push("Back".into());
        let labels: Vec<_> = rows.iter().map(String::as_str).collect();
        draw_list(
            frame,
            font,
            self.message.unwrap_or(if self.entries().is_empty() {
                "Saved passages"
            } else {
                "Hold or → to remove"
            }),
            &labels,
            focus,
        )?;
        Ok(true)
    }

    fn toggle(&mut self, screen: &ReaderScreen<'_>) -> Option<()> {
        let start = screen.anchor();
        let index = self.bookmark(start);
        let store = self.saved.as_mut()?;
        if let Some(i) = index {
            return store.remove(i).ok();
        }
        store.add(mark(screen.reader(), start, None)?).ok()
    }

    // Continue the lookup's hidden interval. Only an explicit Save writes a mark.
    pub fn highlight_word(&mut self, selection: sinopia_core::selection::Selection) {
        self.message = None;
        self.selection = Some(selection);
    }

    pub fn highlight(&mut self, screen: &ReaderScreen<'_>) -> Change {
        self.message = None;
        self.selection = sinopia_core::selection::Selection::new(screen.reader().page_text());
        if self.selection.is_some() {
            Change::Opened
        } else {
            Change::None
        }
    }

    fn select(
        &mut self,
        input: Event,
        screen: &mut ReaderScreen<'_>,
        frame: &Frame,
    ) -> Option<Change> {
        let sel = self.selection.as_mut()?;
        let reader = screen.reader();
        match input {
            Event::Command(Command::Back) => (),
            Event::Touch(Gesture::Tap(x, y))
                if usize::from(y) < frame.height() - usize::from(INSET) =>
            {
                self.message = None;
                return Some(if sel.tap(reader, x, y) {
                    Change::Redraw
                } else {
                    Change::None
                });
            }
            Event::Touch(Gesture::Tap(x, y))
                if usize::from(y) < frame.height() && usize::from(x) < frame.width() =>
            {
                let x = usize::from(x);
                if x >= frame.width() * 3 / 4 {
                    if !sel.anchored() {
                        return Some(Change::None);
                    }
                    let range = sel.range();
                    let mut start = reader.position();
                    let end = start.byte_offset.checked_add(range.end as u64);
                    start.byte_offset += range.start as u64;
                    let result =
                        mark(reader, start, end).and_then(|m| self.saved.as_mut()?.add(m).ok());
                    if result.is_none() {
                        self.message = Some("Cannot save. Check for duplicates or a full list.");
                        return Some(Change::Redraw);
                    }
                    self.refresh(screen);
                } else if x >= frame.width() / 4 {
                    return Some(Change::None);
                }
            }
            _ => return Some(Change::None),
        }
        self.selection = None;
        self.message = None;
        Some(Change::Closed)
    }

    // A successful jump is reported separately so the session can acknowledge
    // the display before saving the new position and resuming the clock.
    pub fn input(
        &mut self,
        input: Event,
        screen: &mut ReaderScreen<'_>,
        frame: &Frame,
    ) -> Option<Change> {
        if self.selection.is_some() {
            return self.select(input, screen, frame);
        }
        use Command::*;
        let Some(mut i) = self.focus else {
            if !matches!(
                input,
                Event::Command(Down) | Event::Touch(Gesture::Swipe(Direction::Up))
            ) {
                return None;
            }
            self.focus = Some(0);
            self.page = 0;
            self.message = None;
            return Some(Change::Opened);
        };
        let n = self.count();
        let key = match input {
            Event::Command(key) => key,
            Event::Touch(Gesture::Swipe(Direction::Right)) => Back,
            Event::Touch(Gesture::Swipe(Direction::Up)) => Down,
            Event::Touch(Gesture::Swipe(Direction::Down)) => Up,
            Event::Touch(Gesture::Hold(x, y)) if self.removing.is_none() => {
                let Some(row) = touch::list_row(frame, n, x, y) else {
                    return Some(Change::None);
                };
                i = row;
                Right
            }
            Event::Touch(Gesture::Tap(x, y)) => {
                let Some(row) = touch::list_row(frame, n, x, y) else {
                    return Some(Change::None);
                };
                i = row;
                Select
            }
            _ => return Some(Change::None),
        };
        self.message = None;
        if let Some(index) = self.removing
            && matches!(key, Back | Select)
        {
            self.removing = None;
            if key == Select && i == 1 {
                if self
                    .saved
                    .as_mut()
                    .is_some_and(|marks| marks.remove(index).is_ok())
                {
                    self.refresh(screen);
                    self.focus = None;
                    return Some(Change::Closed);
                }
                self.message = Some("Cannot remove mark");
            }
            self.focus = Some(1 + index % PAGE);
            return Some(Change::Redraw);
        }
        match key {
            Right if self.removing.is_none() && i > 0 && i <= PAGE => {
                let index = self.page * PAGE + i - 1;
                if index >= self.entries().len() {
                    return Some(Change::None);
                }
                self.removing = Some(index);
                i = 0;
            }
            Up => i = i.saturating_sub(1),
            Down => i = (i + 1).min(n - 1),
            Back | Select if key == Back || i == n - 1 => self.focus = None,
            Select if i == 0 => {
                if self.toggle(screen).is_some() {
                    self.focus = None;
                } else {
                    self.message = Some("Cannot save mark");
                }
            }
            Select if self.entries().len() > PAGE && i == n - 2 => {
                self.page = (self.page + 1) % self.entries().len().div_ceil(PAGE);
                i = 1;
            }
            Select => {
                let anchor = self.entries()[self.page * PAGE + i - 1].start;
                if anchor == screen.anchor() || screen.restore(anchor).unwrap_or(false) {
                    self.focus = None;
                } else {
                    self.message = Some("Passage unavailable");
                }
            }
            _ => return Some(Change::None),
        }
        if self.focus.is_none() {
            return Some(Change::Closed);
        }
        self.focus = Some(i);
        Some(Change::Redraw)
    }
}
