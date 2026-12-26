//! Portrait reading menu. The host retains the page and performs the action
//! after input. Moving focus never dispatches a command to the reader.
use super::{Event, UI_FONT};
use crate::waveshare::Button;
use sinopia_core::{Frame, Input, PixelFormat, touch::Gesture};
use std::io;

mod draw;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Redraw,
    Close,
    Home,
    Sync,
    Contents,
    Marks,
    Library,
    Typography,
    Tools,
    Light,
    Sleep,
}

pub struct Menu {
    focus: usize,
    connected: bool,
}

#[derive(Clone, Copy)]
struct Target {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    action: Action,
}

impl Target {
    const fn row(y: usize, action: Action) -> Self {
        Self {
            x: 24,
            y,
            width: 432,
            height: 104,
            action,
        }
    }

    const fn button(x: usize, action: Action) -> Self {
        Self {
            x,
            y: 584,
            width: 208,
            height: 88,
            action,
        }
    }

    fn contains(self, x: usize, y: usize) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }
}

// Each target starts and ends on a byte boundary for Mono1 inversion.
// The header X duplicates Resume for touch and needs no extra key stop.
const TARGETS: [Target; 9] = [
    Target {
        x: 24,
        y: 16,
        width: 152,
        height: 72,
        action: Action::Marks,
    },
    Target {
        x: 192,
        y: 16,
        width: 176,
        height: 72,
        action: Action::Contents,
    },
    Target::row(108, Action::Library),
    Target::row(224, Action::Typography),
    Target::row(340, Action::Tools),
    Target::row(456, Action::Light),
    Target::button(24, Action::Sleep),
    Target::button(248, Action::Close),
    Target {
        x: 24,
        y: 688,
        width: 432,
        height: 66,
        action: Action::Home,
    },
];
// Keep the offline menu and its hit areas unchanged. When the host has
// a review transport, the Home row shares space with Sync.
const CONNECTED: [Target; 10] = [
    TARGETS[0],
    TARGETS[1],
    TARGETS[2],
    TARGETS[3],
    TARGETS[4],
    TARGETS[5],
    TARGETS[6],
    TARGETS[7],
    Target {
        width: 224,
        ..TARGETS[8]
    },
    Target {
        x: 264,
        width: 192,
        action: Action::Sync,
        ..TARGETS[8]
    },
];

const DISMISS: Target = Target {
    x: 384,
    y: 18,
    width: 72,
    height: 72,
    action: Action::Close,
};

impl Default for Menu {
    fn default() -> Self {
        Self::new(false)
    }
}
impl Menu {
    pub(crate) fn new(connected: bool) -> Self {
        Self {
            connected,
            // Library stays the first selection. Previous reaches Contents.
            focus: 2,
        }
    }

    fn targets(&self) -> &'static [Target] {
        if self.connected { &CONNECTED } else { &TARGETS }
    }

    pub fn draw(&self, frame: &mut Frame) -> io::Result<()> {
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        draw::paint(frame, self.targets(), self.targets()[self.focus])
    }

    pub fn input(&mut self, event: Event) -> Action {
        match event {
            Event::Touch(Gesture::Tap(x, y)) => self
                .targets()
                .iter()
                .chain([&DISMISS])
                .find(|target| target.contains(usize::from(x), usize::from(y)))
                .map_or(Action::None, |target| target.action),
            Event::Button(Button::Middle) => self.targets()[self.focus].action,
            Event::Button(Button::HoldMiddle) => Action::Close,
            Event::Button(Button::Page(input)) => {
                let old = self.focus;
                self.focus = match input {
                    Input::Previous => old.saturating_sub(1),
                    Input::Next => (old + 1).min(self.targets().len() - 1),
                };
                if self.focus == old {
                    Action::None
                } else {
                    Action::Redraw
                }
            }
            _ => Action::None,
        }
    }
}
