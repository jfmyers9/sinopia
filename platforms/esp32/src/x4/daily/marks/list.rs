//! Four rows, selected by their index into the original bounded record set.
//! Changing filters or pages never copies an excerpt or changes a saved anchor.
use super::super::device::list::{chevron, fill, invert, outline};
use super::*;
use sinopia_core::{controls::bookshelf::Labels, touch::Direction};

const PAGE: usize = 4;
const FIRST: usize = 5;
pub(super) const CLOSE: usize = 11;
#[derive(Default)]
pub(super) struct List {
    filter: Filter,
    page: usize,
    pub(super) last: usize,
    pub(super) held: bool,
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
    fn row_index(&self, row: usize) -> Option<usize> {
        self.list
            .filter
            .page(self.entries(), self.list.page, PAGE)
            .nth(row - FIRST)
            .map(|(index, _)| index)
    }

    fn available(&self, i: usize, count: usize) -> bool {
        match i {
            0..=4 => self.marks.is_some(),
            5..=8 => self.list.page * PAGE + i - FIRST < count,
            9 => self.list.page > 0,
            10 => (self.list.page + 1) * PAGE < count,
            _ => i == CLOSE,
        }
    }
    pub(super) fn draw_list(&self, frame: &mut Frame, reader: &TextReader<'_>) -> Result<()> {
        let title = Labels::new(crate::x4::UI_FONT)?;
        let font = Labels::new(sinopia_fonts::SANS)?;
        frame.clear();
        title.line(frame, 37., "Saved passages", 144..456, 44, true);
        fill(frame, 24, 85, 432, 2);
        let counts = Filter::counts(self.entries());
        let count = counts[self.list.filter as usize];
        if let Some(msg) = self.error {
            font.line(frame, 23., msg, 24..456, 677, true);
        } else if count == 0 {
            font.line(frame, 26., self.list.filter.empty(), 24..456, 425, true);
        }
        if count > PAGE {
            font.line(
                frame,
                26.,
                &format!("{} / {}", self.list.page + 1, count.div_ceil(PAGE)),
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
            let selected = i == self.list.filter as usize + 2;
            if (FIRST..FIRST + PAGE).contains(&i) {
                let Some(idx) = self.row_index(i) else {
                    continue;
                };
                let m = &self.entries()[idx];
                let caption = format!("{}   ·   {}", m.kind(), m.chapter_label(reader));
                font.line(frame, 22., &caption, 36..418, y - 21, false);
                title.line(frame, 27., &m.excerpt, 36..418, y + 14, false);
                chevron(frame, 444, y, true);
                fill(frame, x, top + h, w, 1);
            } else {
                let tab;
                let label = match i {
                    0 if self.bookmark().is_some() => "Bookmarked",
                    0 => "Bookmark page",
                    1 => "Highlight text",
                    2..=4 => {
                        tab = format!("{}  {}", Filter::TABS[i - 2].label(), counts[i - 2]);
                        &tab
                    }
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
        let count = self.list.filter.rows(self.entries()).count();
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
            Event::Touch(Gesture::Swipe(Direction::Left | Direction::Up)) => 10,
            Event::Touch(Gesture::Swipe(Direction::Right | Direction::Down)) => 9,
            Event::Touch(Gesture::Tap(x, y) | Gesture::Hold(x, y)) => {
                let Some(i) = (0..=CLOSE).find(|&i| {
                    let (l, cy, w, h) = bounds(i);
                    (l..l + w).contains(&usize::from(x)) && usize::from(y).abs_diff(cy) <= h / 2
                }) else {
                    return Action::None;
                };
                if matches!(event, Event::Touch(Gesture::Hold(..))) {
                    if !(FIRST..FIRST + PAGE).contains(&i) {
                        return Action::None;
                    }
                    let Some(idx) = self.row_index(i) else {
                        return Action::None;
                    };
                    self.list.held = true;
                    self.list.last = i;
                    return self.go(Page::Remove(idx), 6);
                }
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
                self.list.filter = Filter::TABS[row - 2];
                self.list.page = 0;
                self.go(Page::Main, row)
            }
            5..=8 => {
                let Some(i) = self.row_index(row) else {
                    return Action::None;
                };
                self.go(Page::Detail(i), 3)
            }
            9 | 10 => {
                if row == 9 {
                    self.list.page -= 1
                } else {
                    self.list.page += 1
                }
                self.go(Page::Main, FIRST)
            }
            _ => self.back(),
        }
    }
}
