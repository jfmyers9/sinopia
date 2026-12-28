//! The chapter panel overlays the acknowledged page, never the other way around.
use super::Event;
use crate::waveshare::Button;
use sinopia_core::{Frame, Input, PixelFormat, TextReader, touch::Gesture};
use std::io;

mod contents;
pub(crate) use contents::{ChapterAction, Contents};
pub(crate) mod draw;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Redraw,
    Close,
    Sync,
    ReadingTime,
    Stats,
    Contents,
    Chapter(usize),
    Notes,
    JumpBack,
    Marks,
    Library,
    Typography,
    Tools,
    Light,
    Sleep,
}

#[derive(Default)]
pub struct Menu {
    focus: usize,
    connected: bool,
    pub(crate) reading_time: bool,
    notes: bool,
    return_link: bool,
    chapter: usize,
    count: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Rect(pub usize, pub usize, pub usize, pub usize);
impl Rect {
    pub(crate) fn contains(self, x: u16, y: u16) -> bool {
        let Self(l, t, w, h) = self;
        (l..l + w).contains(&usize::from(x)) && (t..t + h).contains(&usize::from(y))
    }
}

const TOP: usize = 280;
const LINK_TOP: usize = 200;
const PREV: Rect = Rect(24, 304, 72, 72);
const NEXT: Rect = Rect(384, 304, 72, 72);
const TARGETS: usize = 14;

impl Menu {
    pub(crate) fn new(connected: bool) -> Self {
        Self {
            connected,
            ..Self::default()
        }
    }
    pub(crate) fn links(mut self, notes: bool, return_link: bool) -> Self {
        self.notes = notes;
        self.return_link = return_link;
        self
    }

    fn top(&self) -> usize {
        if self.reading_time {
            if self.notes || self.return_link {
                120
            } else {
                LINK_TOP
            }
        } else if self.notes || self.return_link {
            LINK_TOP
        } else {
            TOP
        }
    }

    fn target(&self, index: usize) -> Option<(Rect, Action)> {
        use Action::*;
        let action = match index {
            0 => Contents,
            1 => Marks,
            2 => Typography,
            3 => Light,
            4 if self.connected => Sync,
            4 => Stats,
            5 => Tools,
            6 => Library,
            7 => Sleep,
            8 => Close,
            9 if self.chapter > 0 => return Some((PREV, Chapter(self.chapter - 1))),
            10 if self.chapter + 1 < self.count => return Some((NEXT, Chapter(self.chapter + 1))),
            11 if self.notes => {
                return Some((
                    Rect(24, 218, if self.return_link { 210 } else { 432 }, 64),
                    Notes,
                ));
            }
            12 if self.return_link => {
                return Some((
                    if self.notes {
                        Rect(246, 218, 210, 64)
                    } else {
                        Rect(24, 218, 432, 64)
                    },
                    JumpBack,
                ));
            }
            13 if self.reading_time => {
                return Some((Rect(24, self.top() + 18, 432, 64), ReadingTime));
            }
            _ => return Option::None,
        };
        let x = 24 + 148 * (index % 3);
        let (y, height) = match index / 3 {
            0 => (420, 110),
            1 => (540, 110),
            _ => (682, 88),
        };
        Some((Rect(x, y, 136, height), action))
    }

    pub fn draw(&self, frame: &mut Frame) -> io::Result<()> {
        draw::paint(self, frame, None)
    }
    pub(crate) fn draw_on(
        &mut self,
        frame: &mut Frame,
        book: &Frame,
        reader: &TextReader<'_>,
    ) -> io::Result<()> {
        self.chapter = reader.chapter_index().unwrap_or(0);
        self.count = reader.chapter_count();
        draw::paint(self, frame, Some((book, reader)))
    }

    pub fn input(&mut self, event: Event) -> Action {
        match event {
            Event::Touch(Gesture::Tap(0..480, y)) if usize::from(y) < self.top() => Action::Close,
            Event::Touch(Gesture::Tap(x, y)) => (0..TARGETS)
                .filter_map(|i| self.target(i))
                .find(|(rect, _)| rect.contains(x, y))
                .map_or(Action::None, |(_, a)| a),
            Event::Button(Button::Middle) => {
                self.target(self.focus).map_or(Action::None, |(_, a)| a)
            }
            Event::Button(Button::HoldMiddle) => Action::Close,
            Event::Button(Button::Page(key)) => {
                let step = if key == Input::Next { 1 } else { TARGETS - 1 };
                loop {
                    self.focus = (self.focus + step) % (TARGETS);
                    if self.target(self.focus).is_some() {
                        return Action::Redraw;
                    }
                }
            }
            _ => Action::None,
        }
    }
}
