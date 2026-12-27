//! Four rows, selected by their index into the original bounded record set.
//! Changing filters or pages never copies an excerpt or changes a saved anchor.
use super::super::device::list::{chevron, fill, invert, outline};
use super::*;
use sinopia_core::controls::bookshelf::Labels;

const PAGE: usize = 4;
const FIRST: usize = 5;
pub(super) const CLOSE: usize = 11;
#[derive(Default)]
pub(super) struct List {
    filter: usize,
    base: usize,
    pub(super) last: usize,
}

fn bounds(i: usize) -> (usize, usize, usize, usize) {
    match i {
        0 | 1 => (24 + 220 * i, 135, 212, 68),
        2..=4 => (24 + (i - 2) * 144, 218, 144, 62),
        5..=8 => (24, 307 + (i - FIRST) * 104, 432, 100),
        9 | 10 => (24 + 300 * (i - 9), 733, 132, 66),
        _ => (24, 44, 110, 60),
    }
}
impl Panel {
    fn filtered(&self) -> impl Iterator<Item = usize> + '_ {
        self.entries().iter().enumerate().filter_map(|(i, m)| {
            (self.list.filter == 0 || self.list.filter == 1 + usize::from(m.end.is_some()))
                .then_some(i)
        })
    }

    fn available(&self, i: usize, count: usize) -> bool {
        match i {
            0..=4 => self.marks.is_some(),
            5..=8 => self.list.base + i - FIRST < count,
            9 => self.list.base > 0,
            10 => self.list.base + PAGE < count,
            _ => i == CLOSE,
        }
    }
    pub(super) fn draw_list(&self, frame: &mut Frame, reader: &TextReader<'_>) -> Result<()> {
        let title = Labels::new(crate::x4::UI_FONT)?;
        let font = Labels::new(sinopia_fonts::SANS)?;
        frame.clear();
        title.line(frame, 37., "Saved passages", 144..456, 44, true);
        fill(frame, 24, 85, 432, 2);
        let count = self.filtered().count();
        if let Some(msg) = self.error {
            font.line(frame, 23., msg, 24..456, 677, true);
        } else if count == 0 {
            font.line(
                frame,
                26.,
                ["No saved passages", "No bookmarks", "No highlights"][self.list.filter],
                24..456,
                425,
                true,
            );
        }
        if count > PAGE {
            font.line(
                frame,
                26.,
                &format!("{} / {}", self.list.base / PAGE + 1, count.div_ceil(PAGE)),
                158..322,
                733,
                true,
            );
        }
        for i in 0..=CLOSE {
            if !self.available(i, count) {
                continue;
            }
            let (x, y, w, h) = bounds(i);
            let top = y - h / 2;
            let selected = i == self.list.filter + 2;
            if (FIRST..FIRST + PAGE).contains(&i) {
                let Some(idx) = self.filtered().nth(self.list.base + i - FIRST) else {
                    continue;
                };
                let m = &self.entries()[idx];
                let kind = if m.end.is_some() {
                    "Highlight"
                } else {
                    "Bookmark"
                };
                let name = m
                    .start
                    .chapter
                    .and_then(|n| reader.chapter_label(n as usize))
                    .filter(|s| !s.is_empty());
                let caption = match name {
                    Some(s) => format!("{kind}   ·   {}", excerpt(s)),
                    None => format!("{kind}   ·   Chapter {}", chapter(m.start)),
                };
                font.line(frame, 22., &caption, 36..418, y - 21, false);
                title.line(frame, 27., &m.excerpt, 36..418, y + 14, false);
                chevron(frame, 444, y, true);
                fill(frame, x, top + h, w, 1);
            } else {
                let label = match i {
                    0 if self.bookmark().is_some() => "Bookmarked",
                    0 => "Bookmark page",
                    1 => "Highlight text",
                    2 => "All",
                    3 => "Bookmarks",
                    4 => "Highlights",
                    9 => "Prev",
                    10 => "Next",
                    _ => "Back",
                };
                outline(frame, x, top, w, h);
                font.line(
                    frame,
                    if w == 144 { 22. } else { 25. },
                    label,
                    x + 6..x + w - 6,
                    y,
                    true,
                );
            }
            if selected || i == self.focus {
                invert(frame, x, x + w, top, h);
            }
            if (2..=4).contains(&i) && self.focus == i {
                fill(frame, x + 4, top + h + 2, w - 8, 4);
            }
        }
        Ok(())
    }
    pub(super) fn list_input(&mut self, event: Event, reader: &TextReader<'_>) -> Action {
        let count = self.filtered().count();
        let row = match event {
            Event::Button(Button::HoldMiddle) => return self.back(),
            Event::Button(Button::Page(key)) => {
                loop {
                    self.focus =
                        (self.focus + if key == Input::Next { 1 } else { CLOSE }) % (CLOSE + 1);
                    if self.available(self.focus, count) {
                        break;
                    }
                }
                return Action::Redraw;
            }
            Event::Button(Button::Middle) => self.focus,
            Event::Touch(Gesture::Tap(x, y)) => {
                let Some(i) = (0..=CLOSE).find(|&i| {
                    let (l, cy, w, h) = bounds(i);
                    (l..l + w).contains(&usize::from(x)) && usize::from(y).abs_diff(cy) <= h / 2
                }) else {
                    return Action::None;
                };
                i
            }
            _ => return Action::None,
        };
        if !self.available(row, count) {
            return Action::None;
        }
        self.list.last = row;
        match row {
            0 => {
                if let Some(i) = self.bookmark() {
                    self.go(Page::Detail(i), 3)
                } else {
                    self.add(mark(reader, self.anchor, None))
                }
            }
            1 => match Selection::new(reader.page_text()) {
                Some(s) => self.go(Page::Select(s), 0),
                None => self.fail("No words on this page"),
            },
            2..=4 => {
                self.list.filter = row - 2;
                self.list.base = 0;
                self.go(Page::Main, row)
            }
            5..=8 => {
                let Some(i) = self.filtered().nth(self.list.base + row - FIRST) else {
                    return Action::None;
                };
                self.go(Page::Detail(i), 3)
            }
            9 | 10 => {
                if row == 9 {
                    self.list.base -= PAGE
                } else {
                    self.list.base += PAGE
                }
                self.go(Page::Main, FIRST)
            }
            _ => self.back(),
        }
    }
}
