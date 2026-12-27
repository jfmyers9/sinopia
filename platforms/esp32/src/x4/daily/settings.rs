//! X4 Pro quick settings. Light changes take effect immediately. The board
//! owns the light, battery, sleep sequence and the retained reading frame.
use crate::{waveshare::Button, x4::Event};
use sinopia_core::{
    Input,
    touch::{Direction, Gesture},
};

mod draw;
pub(super) use draw::sleeping;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    None,
    Redraw,
    Light(u8, u8),
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Settings {
    levels: [u8; 2],
    focus: usize,
    adjusting: bool,
    restore: u8,
}

// Drawing and tap targets share the same portrait coordinates.
#[derive(Clone, Copy)]
struct Rect(usize, usize, usize, usize);

impl Rect {
    fn contains(self, x: usize, y: usize) -> bool {
        let Self(left, top, width, height) = self;
        (left..left + width).contains(&x) && (top..top + height).contains(&y)
    }
}

const ROWS: [Rect; 4] = [
    Rect(24, 412, 432, 136),
    Rect(24, 548, 432, 136),
    Rect(24, 704, 208, 72),
    Rect(248, 704, 208, 72),
];
const POWER: usize = 2;
const TRACK_START: usize = 120;
const TRACK_WIDTH: usize = 240;
const THUMB: usize = 12;
const STEP: u8 = 5;

fn stepper(top: usize, plus: bool) -> Rect {
    Rect(if plus { 384 } else { 24 }, top + 62, 72, 72)
}

impl Settings {
    pub(super) fn new(brightness: u8, warmth: u8) -> Self {
        Self {
            levels: [brightness.min(100), warmth.min(100)],
            focus: 0,
            adjusting: false,
            restore: if brightness > 0 {
                brightness.min(100)
            } else {
                35
            },
        }
    }

    pub(super) fn input(&mut self, event: Event) -> Action {
        let before = *self;
        match event {
            Event::Button(Button::HoldMiddle) if self.adjusting => self.adjusting = false,
            Event::Button(Button::HoldMiddle) => return Action::Close,
            Event::Button(Button::Middle) => return self.select(),
            Event::Button(Button::Page(key)) => {
                if self.adjusting {
                    self.adjust(key == Input::Next);
                } else {
                    self.move_focus(key == Input::Next);
                }
            }
            Event::Touch(Gesture::Tap(x, y)) => {
                let (x, y) = (usize::from(x), usize::from(y));
                if x < 480 && y < 324 {
                    return Action::Close;
                }
                let Some(row) = ROWS.iter().position(|rect| rect.contains(x, y)) else {
                    return Action::None;
                };
                let top = ROWS[row].1;
                if row >= self.levels.len() || y < top + 60 {
                    self.adjusting &= self.focus == row;
                    self.focus = row;
                    return self.select();
                }
                if stepper(top, false).contains(x, y) || stepper(top, true).contains(x, y) {
                    self.focus = row;
                    self.adjust(x >= 240);
                } else if Rect(
                    TRACK_START - THUMB,
                    top + 62,
                    TRACK_WIDTH + 2 * THUMB + 1,
                    72,
                )
                .contains(x, y)
                {
                    self.focus = row;
                    // Round to the nearest of 21 positions, including both endpoints.
                    let ticks = 100 / usize::from(STEP);
                    let distance = x.saturating_sub(TRACK_START).min(TRACK_WIDTH);
                    self.levels[row] =
                        ((distance * ticks + TRACK_WIDTH / 2) / TRACK_WIDTH) as u8 * STEP;
                }
            }
            Event::Touch(Gesture::Swipe(direction)) => match direction {
                Direction::Up | Direction::Down => {
                    self.adjusting = false;
                    self.move_focus(direction == Direction::Up);
                }
                Direction::Left | Direction::Right if self.focus < self.levels.len() => {
                    self.adjust(direction == Direction::Right);
                }
                _ => {}
            },
            _ => {}
        }
        if self.levels != before.levels {
            Action::Light(self.levels[0], self.levels[1])
        } else if *self != before {
            Action::Redraw
        } else {
            Action::None
        }
    }

    fn move_focus(&mut self, next: bool) {
        self.focus = if next {
            (self.focus + 1).min(ROWS.len() - 1)
        } else {
            self.focus.saturating_sub(1)
        };
    }

    fn adjust(&mut self, increase: bool) {
        let level = &mut self.levels[self.focus];
        *level = if increase {
            (*level + STEP).min(100)
        } else {
            level.saturating_sub(STEP)
        };
    }

    fn select(&mut self) -> Action {
        match self.focus {
            POWER => {
                if self.levels[0] == 0 {
                    self.levels[0] = self.restore
                } else {
                    self.restore = self.levels[0];
                    self.levels[0] = 0;
                }
                Action::Light(self.levels[0], self.levels[1])
            }
            row if row < self.levels.len() => {
                self.adjusting = !self.adjusting;
                Action::Redraw
            }
            _ => Action::Close,
        }
    }
}
