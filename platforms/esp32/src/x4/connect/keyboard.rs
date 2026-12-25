use super::{Button, Event, Gesture, Input, Rect};

// Row directly above the digit keys, available only in password editors.
pub(super) const REVEAL: usize = 6;

const DIGITS: &[u8; 10] = b"1234567890";
const LETTERS: [&[u8; 10]; 4] = [DIGITS, b"qwertyuiop", b"asdfghjkl@", b"zxcvbnm.-_"];
const SYMBOLS: [&[u8; 10]; 4] = [DIGITS, b"!#$%^&*()+", b"=[]{}<>:;/", br#""'`~|\?,@-"#];

#[derive(Clone, Copy, Default)]
pub(super) struct Keyboard {
    pub row: usize,
    pub column: Option<usize>,
    pub caps: bool,
    pub symbols: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Key {
    None,
    Redraw,
    Add(u8),
    Reveal,
    Delete,
    Clear,
    Cancel,
    Done,
}

pub(super) fn rows(password: bool) -> usize {
    REVEAL + usize::from(password)
}

pub(super) fn columns(row: usize) -> usize {
    match row {
        0..=3 => 10,
        4 => 4,
        REVEAL => 1,
        _ => 3,
    }
}

pub(super) fn area(row: usize, column: usize) -> Rect {
    match row {
        REVEAL => Rect(18, 65, 444, 54),
        0..=3 => Rect(11 + 46 * column, 298 + 60 * row, 44, 56),
        4 => [
            Rect(12, 542, 96, 56),
            Rect(112, 542, 96, 56),
            Rect(212, 542, 140, 56),
            Rect(356, 542, 112, 56),
        ][column],
        _ => Rect(12 + 154 * column, 608, 148, 60),
    }
}

impl Keyboard {
    pub(super) fn character(&self, row: usize, col: usize) -> u8 {
        if self.symbols {
            return SYMBOLS[row][col];
        }
        let byte = LETTERS[row][col];
        if self.caps {
            byte.to_ascii_uppercase()
        } else {
            byte
        }
    }

    // Select a row and then a key. At most two short circular lists, so
    // physical navigation never has to traverse the entire keyboard.
    pub(super) fn input(&mut self, event: Event, password: bool) -> Key {
        let rows = rows(password);
        let (r, c) = match event {
            Event::Touch(Gesture::Tap(x, y)) => {
                let Some(hit) = (0..rows).find_map(|r| {
                    (0..columns(r))
                        .find(|&c| area(r, c).hit(x, y))
                        .map(|c| (r, c))
                }) else {
                    return Key::None;
                };
                hit
            }
            Event::Button(Button::Page(key)) => {
                let step = |i: usize, n: usize| match key {
                    Input::Next => (i + 1) % n,
                    Input::Previous => (i + n - 1) % n,
                };
                if let Some(c) = self.column {
                    self.column = Some(step(c, columns(self.row)));
                } else {
                    self.row = step(self.row, rows);
                }
                return Key::Redraw;
            }
            Event::Button(Button::Middle) => match self.column {
                Some(c) => (self.row, c),
                None if columns(self.row) == 1 => (self.row, 0),
                None => {
                    self.column = Some(0);
                    return Key::Redraw;
                }
            },
            Event::Button(Button::HoldMiddle) => {
                return if self.column.take().is_some() {
                    Key::Redraw
                } else {
                    Key::Cancel
                };
            }
            _ => return Key::None,
        };
        // Do not leave a pressed key or its row highlighted on the panel.
        self.row = 0;
        self.column = None;
        match (r, c) {
            (0..=3, _) => Key::Add(self.character(r, c)),
            (REVEAL, _) => Key::Reveal,
            (4, 0) => {
                self.symbols = false;
                self.caps = !self.caps;
                Key::Redraw
            }
            (4, 1) => {
                self.symbols = !self.symbols;
                self.caps = false;
                Key::Redraw
            }
            (4, 2) => Key::Add(b' '),
            (4, 3) => Key::Delete,
            (5, 0) => Key::Cancel,
            (5, 1) => Key::Clear,
            (5, 2) => Key::Done,
            _ => Key::None,
        }
    }
}
