//! Project a flat or nested spine into a fixed eight-row window. No allocation
//! per chapter and no ZIP I/O. Traversal is linear in the admitted spine count.
use super::{Button, Event, Frame, Gesture, Input, Rect, TextReader, draw::*, io};
use alloc::format;
use sinopia_core::{controls::bookshelf::Labels, touch::Direction};

const ROWS: usize = 8;
const START: usize = 96;
const HEIGHT: usize = 76;
const BACK: Rect = Rect(24, 14, 112, 64);
const DONE: Rect = Rect(392, 14, 64, 64);
const PREV: Rect = Rect(24, 716, 124, 64);
const NEXT: Rect = Rect(332, 716, 124, 64);

#[derive(Default)]
pub(crate) struct Contents {
    selected: usize,
    expanded: Option<usize>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum ChapterAction {
    None,
    Redraw,
    Closed,
    Menu,
    Jump(usize),
}

#[derive(Clone, Copy)]
enum Row {
    Part { start: usize, end: usize },
    Chapter(usize),
}
impl Contents {
    pub(crate) fn open(&mut self, reader: &TextReader<'_>) {
        let current = reader.chapter_index().unwrap_or(0);
        let id = reader.chapter_part(current).map(|p| p.0);
        self.expanded = id.map(|id| {
            let mut start = current;
            while start > 0 && reader.chapter_part(start - 1).is_some_and(|p| p.0 == id) {
                start -= 1
            }
            start
        });
        self.selected = self
            .rows(reader)
            .position(|item| matches!(item,Row::Chapter(n) if n==current))
            .unwrap_or(0);
    }
    fn rows<'a>(&self, reader: &'a TextReader<'_>) -> impl Iterator<Item = Row> + 'a {
        let expanded = self.expanded;
        let count = reader.chapter_count();
        let mut first = 0;
        let mut remaining = 0..0;
        core::iter::from_fn(move || {
            if let Some(i) = remaining.next() {
                return Some(Row::Chapter(i));
            }
            if first >= count {
                return None;
            }
            let start = first;
            first += 1;
            if let Some((id, _)) = reader.chapter_part(start) {
                while first < count && reader.chapter_part(first).is_some_and(|p| p.0 == id) {
                    first += 1
                }
                if expanded == Some(start) {
                    remaining = start..first
                }
                Some(Row::Part { start, end: first })
            } else {
                Some(Row::Chapter(start))
            }
        })
    }
    fn activate(&mut self, reader: &TextReader<'_>, index: usize) -> ChapterAction {
        let row = self.rows(reader).nth(index);
        match row {
            Some(Row::Chapter(n)) => ChapterAction::Jump(n),
            Some(Row::Part { start, .. }) => {
                self.expanded = (self.expanded != Some(start)).then_some(start);
                self.selected = self
                    .rows(reader)
                    .position(|r| matches!(r,Row::Part{start:i,..} if i==start))
                    .unwrap_or(0);
                ChapterAction::Redraw
            }
            _ => ChapterAction::None,
        }
    }
    pub(crate) fn input(&mut self, event: Event, reader: &TextReader<'_>) -> ChapterAction {
        use ChapterAction as A;

        let start = self.selected / ROWS * ROWS;
        let old = self.selected;
        let page = match event {
            Event::Button(Button::HoldMiddle) => return A::Closed,
            Event::Button(Button::Middle) => return self.activate(reader, self.selected),
            Event::Button(Button::Page(k)) => {
                self.selected = if k == Input::Next {
                    (self.selected + 1).min(self.rows(reader).count().saturating_sub(1))
                } else {
                    self.selected.saturating_sub(1)
                };
                None
            }
            Event::Touch(Gesture::Tap(x, y)) => {
                if BACK.contains(x, y) {
                    return A::Menu;
                }
                if DONE.contains(x, y) {
                    return A::Closed;
                }
                if Rect(24, START, 432, HEIGHT * ROWS).contains(x, y) {
                    return self.activate(reader, start + (usize::from(y) - START) / HEIGHT);
                }
                if NEXT.contains(x, y) {
                    Some(true)
                } else if PREV.contains(x, y) {
                    Some(false)
                } else {
                    None
                }
            }
            Event::Touch(Gesture::Swipe(dir)) => {
                Some(matches!(dir, Direction::Left | Direction::Up))
            }
            _ => None,
        };
        if let Some(next) = page {
            if next && start + ROWS < self.rows(reader).count() {
                self.selected = start + ROWS
            }
            if !next && start > 0 {
                self.selected = start - ROWS
            }
        }
        if self.selected == old {
            A::None
        } else {
            A::Redraw
        }
    }
    pub(crate) fn draw(
        &self,
        reader: &TextReader<'_>,
        frame: &mut Frame,
        font: &[u8],
    ) -> io::Result<()> {
        sheet(frame, None, 0)?;
        let serif = Labels::new(font).map_err(io::Error::other)?;
        let sans = Labels::new(sinopia_fonts::SANS).map_err(io::Error::other)?;
        outline(frame, BACK);
        arrow(frame, 43, 46, false);
        sans.line(frame, 25., "Back", 55..127, 46, true);
        serif.line(frame, 40., "Contents", 136..352, 46, true);
        for i in 0..25 {
            for x in [412 + i, 436 - i] {
                fill(frame, Rect(x, 34 + i, 3, 3))
            }
        }
        fill(frame, Rect(24, 90, 432, 2));
        let start = self.selected / ROWS * ROWS;
        let current = reader.chapter_index().unwrap_or(0);
        let mut count = 0;
        for (n, row) in self.rows(reader).enumerate() {
            count += 1;
            if !(start..start + ROWS).contains(&n) {
                continue;
            }
            let top = START + HEIGHT * (n - start);
            let y = top + HEIGHT / 2;
            match row {
                Row::Part { start, end } => {
                    let title = reader.chapter_part(start).map_or("", |p| p.1);
                    if self.expanded == Some(start) {
                        for d in 0..10 {
                            for x in [48 - d, 48 + d] {
                                fill(frame, Rect(x, y + 4 - d, 3, 3))
                            }
                        }
                    } else {
                        arrow(frame, 48, y, true)
                    }
                    sans.line(frame, 27., title, 75..328, y, false);
                    sans.line(
                        frame,
                        22.,
                        &format!("{}–{}", start + 1, end),
                        330..456,
                        y,
                        true,
                    );
                    if (start..end).contains(&current) {
                        fill(frame, Rect(24, top + 6, 5, HEIGHT - 12))
                    }
                }
                Row::Chapter(i) => {
                    let indent = if reader.chapter_part(i).is_some() {
                        16
                    } else {
                        0
                    };
                    sans.line(
                        frame,
                        22.,
                        &format!("{}", i + 1),
                        30 + indent..74 + indent,
                        y,
                        true,
                    );
                    serif.line(
                        frame,
                        29.,
                        reader.chapter_label(i).unwrap_or("Chapter"),
                        83 + indent..412,
                        y,
                        false,
                    );
                    if i == current {
                        fill(frame, Rect(24, top + 6, 5, HEIGHT - 12));
                        for x in [425, 438] {
                            outline(frame, Rect(x, y - 10, 15, 21))
                        }
                    } else {
                        arrow(frame, 436, y, true);
                    }
                }
            }
            if self.selected == n {
                invert(frame, Rect(24, top + 3, 432, HEIGHT - 6))
            }
            fill(frame, Rect(24, top + HEIGHT - 1, 432, 1));
        }
        if count > ROWS {
            for (enabled, rect, text) in [
                (start > 0, PREV, "‹  Prev"),
                (start + ROWS < count, NEXT, "Next  ›"),
            ] {
                if enabled {
                    outline(frame, rect);
                    sans.line(frame, 26., text, rect.0..rect.0 + rect.2, 748, true)
                }
            }
            sans.line(
                frame,
                25.,
                &format!("{} / {}", start / ROWS + 1, count.div_ceil(ROWS)),
                150..330,
                748,
                true,
            );
        }
        Ok(())
    }
}
