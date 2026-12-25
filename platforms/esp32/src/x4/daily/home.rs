//! X4 Pro Home. The host supplies the current book and its acknowledged
//! totals. This view owns no reader, storage, time source or display.
use crate::{waveshare::Button, x4::Event};
use sinopia_core::{Frame, Input, PixelFormat, touch::Gesture};
use std::io;

mod draw;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Action {
    None,
    Redraw,
    Statistics,
    Continue,
    Library,
    Settings,
    #[allow(dead_code)] // Removed with the parent router arm during integration.
    Sleep,
    Catalog,
}

#[derive(Clone, Copy)]
struct Rect(usize, usize, usize, usize);

impl Rect {
    fn contains(self, x: usize, y: usize) -> bool {
        let Self(left, top, w, h) = self;
        (left..left + w).contains(&x) && (top..top + h).contains(&y)
    }
}

const JACKET: Rect = Rect(24, 108, 432, 272);
const TARGETS: [(Rect, Action); 4] = [
    (Rect(24, 392, 432, 84), Action::Statistics),
    (Rect(24, 488, 432, 80), Action::Continue),
    (Rect(24, 592, 208, 136), Action::Library),
    (Rect(248, 592, 208, 136), Action::Settings),
];

const ONLINE: [(Rect, Action); 5] = [
    TARGETS[0],
    TARGETS[1],
    TARGETS[2],
    TARGETS[3],
    (Rect(24, 738, 432, 56), Action::Catalog),
];

pub(super) struct Home {
    pub(super) online: bool,
    has_book: bool,
    cover: Option<alloc::rc::Rc<Frame>>,
    focus: usize,
}

impl Home {
    pub(super) fn new(has_book: bool) -> Self {
        Self {
            online: false,
            has_book,
            cover: None,
            // Previous from Continue reaches Stats. Next still opens Library.
            focus: if has_book { 1 } else { 2 },
        }
    }

    pub(super) fn with_cover(mut self, cover: Option<alloc::rc::Rc<Frame>>) -> Self {
        self.cover = cover.filter(|image| {
            self.has_book
                && (image.width(), image.height(), image.format()) == (144, 224, PixelFormat::Mono1)
        });
        self
    }

    pub(super) fn connected(mut self, online: bool) -> Self {
        self.online = cfg!(feature = "catalog") && online;
        self
    }

    fn first(&self) -> usize {
        if self.has_book { 0 } else { 2 }
    }

    fn targets(&self) -> &'static [(Rect, Action)] {
        if self.online { &ONLINE } else { &TARGETS }
    }

    pub(super) fn draw(
        &self,
        frame: &mut Frame,
        title: Option<&str>,
        active_ms: u64,
        turns: u64,
        author: Option<&str>,
    ) -> io::Result<()> {
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        draw::paint(self, frame, title, active_ms, turns, author)
    }

    pub(super) fn input(&mut self, event: Event) -> Action {
        let first = self.first();
        match event {
            Event::Button(Button::Page(key)) => {
                let next = match key {
                    Input::Previous => self.focus.saturating_sub(1).max(first),
                    Input::Next => (self.focus + 1).min(self.targets().len() - 1),
                };
                if next == self.focus {
                    return Action::None;
                }
                self.focus = next;
                Action::Redraw
            }
            Event::Button(Button::Middle) => self.targets()[self.focus].1,
            Event::Button(Button::HoldMiddle) if self.has_book => Action::Continue,
            Event::Touch(Gesture::Tap(x, y)) => {
                let (x, y) = (usize::from(x), usize::from(y));
                if self.has_book && JACKET.contains(x, y) {
                    return Action::Continue;
                }
                self.targets()[first..]
                    .iter()
                    .find(|(area, _)| area.contains(x, y))
                    .map_or(Action::None, |(_, action)| *action)
            }
            _ => Action::None,
        }
    }
}
