//! Session-only BookOrbit progress check. The host performs the read and
//! rechecks the date and sets the clock only on Check. This view never starts I/O.
use super::Event;
use crate::waveshare::Button;
use alloc::vec::Vec;
use sinopia_core::{Frame, Input, PixelFormat, touch::Gesture};
use std::io;

mod draw;
mod keyboard;
use keyboard::{Key, Keyboard};
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    None,
    Redraw,
    Close,
    /// Test the network using only the first two fields. No sync or time change.
    Wifi,
    /// Check the calendar date before setting UTC and requesting a read-only review.
    Check,
}

const LABELS: [&str; 6] = [
    "Wi-Fi name (SSID)",
    "Wi-Fi password",
    "HTTPS origin",
    "Sync username",
    "Sync password",
    "Current UTC",
];
const LIMIT: [usize; 6] = [32, 63, 160, 256, 512, 12];
const ORIGIN: usize = 2;
const UTC: usize = 5;
const PREFIX: &str = "https://";
const CANCEL: usize = 6;
const WIFI: usize = 7;
const CHECK: usize = 8;
const MEMORY_ERROR: &str = "Low memory. Cancel and try again.";

fn secret(index: usize) -> bool {
    matches!(index, 1 | 4)
}

// No Debug or Clone for entered values. Allocate each buffer once, and
// overwrite discarded bytes, including on a cancelled or superseded draft.
#[derive(Default)]
struct Value(Vec<u8>);

impl Value {
    fn text(&self) -> &str {
        core::str::from_utf8(&self.0).expect("printable ASCII keyboard")
    }

    fn truncate(&mut self, len: usize) {
        self.0[len..].fill(0);
        self.0.truncate(len);
    }
}

impl Drop for Value {
    fn drop(&mut self) {
        self.truncate(0);
    }
}

/// One local editing session. The six committed ASCII fields total at most
/// 1,035 bytes plus one draft of at most 512 bytes. Each event handles at
/// most one key or validates one bounded form. Back cancels a draft first.
#[derive(Default)]
pub struct Form {
    values: [Value; 6],
    focus: usize,
    edit: Option<Editor>,
    message: Option<&'static str>,
}

struct Editor {
    draft: Value,
    keyboard: Keyboard,
    overflow: bool,
}

#[derive(Clone, Copy)]
struct Rect(usize, usize, usize, usize);

impl Rect {
    fn hit(self, x: u16, y: u16) -> bool {
        let Self(left, top, w, h) = self;
        (left..left + w).contains(&usize::from(x)) && (top..top + h).contains(&usize::from(y))
    }
}

fn target(index: usize) -> Rect {
    match index {
        CANCEL => Rect(20, 672, 104, 64),
        WIFI => Rect(132, 672, 132, 64),
        CHECK => Rect(272, 672, 188, 64),
        _ => Rect(20, 107 + index * 90, 440, 78),
    }
}

impl Form {
    /// Committed SSID, Wi-Fi password, bare HTTPS origin, sync username
    /// and sync password. Drop the form after the one-shot check.
    pub fn fields(&self) -> (&str, &str, &str, &str, &str) {
        let [ssid, wifi, origin, username, password, _] = &self.values;
        (
            ssid.text(),
            wifi.text(),
            origin.text(),
            username.text(),
            password.text(),
        )
    }

    /// User-supplied UTC in YYYYMMDDhhmm order. No timezone conversion.
    pub fn utc(&self) -> &str {
        self.values[UTC].text()
    }

    pub fn draw(&self, frame: &mut Frame) -> io::Result<()> {
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        draw::paint(self, frame)
    }

    pub fn input(&mut self, event: Event) -> Action {
        if event == Event::Sleep {
            return self.close();
        }
        if let Some(editor) = &mut self.edit {
            let key = editor.keyboard.input(event, self.focus == UTC);
            return self.edit_key(key);
        }
        match event {
            Event::Button(Button::HoldMiddle) => self.close(),
            Event::Button(Button::Middle) => self.activate(self.focus),
            Event::Button(Button::Page(key)) => {
                let next = match key {
                    Input::Next => (self.focus + 1).min(CHECK),
                    Input::Previous => self.focus.saturating_sub(1),
                };
                if next == self.focus {
                    return Action::None;
                }
                self.focus = next;
                self.message = None;
                Action::Redraw
            }
            Event::Touch(Gesture::Tap(x, y)) => (0..=CHECK)
                .find(|&i| target(i).hit(x, y))
                .map_or(Action::None, |i| self.activate(i)),
            _ => Action::None,
        }
    }

    fn close(&mut self) -> Action {
        *self = Self::default();
        Action::Close
    }

    fn activate(&mut self, index: usize) -> Action {
        self.message = None;
        match index {
            CANCEL => self.close(),
            WIFI | CHECK => {
                let required = if index == WIFI { 2 } else { self.values.len() };
                for (i, value) in self.values[..required].iter().enumerate() {
                    if let Some(error) = invalid(i, value.text()) {
                        self.focus = i;
                        self.message = Some(error);
                        return Action::Redraw;
                    }
                }
                if index == WIFI {
                    Action::Wifi
                } else {
                    Action::Check
                }
            }
            _ => {
                self.focus = index;
                let mut draft = Value::default();
                if draft.0.try_reserve_exact(LIMIT[index]).is_err() {
                    self.message = Some(MEMORY_ERROR);
                    return Action::Redraw;
                }
                draft.0.extend_from_slice(&self.values[index].0);
                if index == ORIGIN && draft.0.is_empty() {
                    draft.0.extend_from_slice(PREFIX.as_bytes());
                }
                self.edit = Some(Editor {
                    draft,
                    keyboard: Keyboard::default(),
                    overflow: false,
                });
                Action::Redraw
            }
        }
    }

    fn edit_key(&mut self, key: Key) -> Action {
        let editor = self.edit.as_mut().expect("active field");
        let value = &mut editor.draft;
        let min = if self.focus == ORIGIN {
            PREFIX.len()
        } else {
            0
        };
        match key {
            Key::None => return Action::None,
            Key::Redraw => return Action::Redraw,
            Key::Cancel => self.edit = None,
            Key::Done if editor.overflow => return Action::Redraw,
            Key::Done => {
                if let Some(message) = invalid(self.focus, value.text()) {
                    self.message = Some(message);
                    return Action::Redraw;
                }
                self.values[self.focus] = core::mem::take(value);
                self.edit = None;
                if self.focus < UTC {
                    self.focus += 1;
                }
            }
            Key::Delete | Key::Clear => {
                editor.overflow = false;
                let len = if key == Key::Clear {
                    min
                } else {
                    value.0.len().saturating_sub(1).max(min)
                };
                value.truncate(len);
            }
            Key::Add(c) => {
                if value.0.len() >= LIMIT[self.focus] {
                    editor.overflow = true;
                    self.message = Some("Field full. Delete or clear to continue.");
                    return Action::Redraw;
                }
                value.0.push(c);
            }
        }
        self.message = None;
        Action::Redraw
    }
}

fn invalid(index: usize, field: &str) -> Option<&'static str> {
    match index {
        0 if field.trim().is_empty() => Some("Enter a Wi-Fi name."),
        1 if field.len() < 8 => Some("Wi-Fi password needs 8–63 characters."),
        ORIGIN if parse_origin(field).is_none() => Some("Use a name like reader.test. No path."),
        3 if field.is_empty() || field != field.trim() => {
            Some("Enter a username without outer spaces.")
        }
        4 if field.is_empty() => Some("Enter the sync password."),
        UTC => utc_error(field),
        _ => None,
    }
}

// Catch typos before the host consumes the one-shot form. The firmware
// remains responsible for checking and converting the date before TLS.
fn utc_error(field: &str) -> Option<&'static str> {
    if field.len() != 12 || !field.bytes().all(|c| c.is_ascii_digit()) {
        return Some("Enter 12 digits in YYYYMMDDhhmm order.");
    }
    let year = field[..4].parse::<u16>().expect("four digits");
    if !(2024..2100).contains(&year) {
        return Some("Use a year from 2024 to 2099.");
    }
    let pair = |i: usize| field[i..i + 2].parse::<u8>().expect("two digits");
    let days = match pair(4) {
        2 => 28 + u8::from(year % 4 == 0),
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return Some("Month must be 01 to 12."),
    };
    if !(1..=days).contains(&pair(6)) {
        return Some("Check the day for this month.");
    }
    if pair(8) > 23 || pair(10) > 59 {
        return Some("Use UTC time from 00:00 to 23:59.");
    }
    None
}

/// Parse the HTTPS destination for both the editor and transport. Returns
/// (authority, DNS host, port) without a trailing slash. The transport
/// permits a full 253-byte DNS name even though the editor caps input at 160.
pub fn parse_origin(value: &str) -> Option<(&str, &str, u16)> {
    if value.len() > 268 {
        return None;
    }
    let authority = value.strip_prefix(PREFIX)?;
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    let (host, port) = match authority.split_once(':') {
        Some((host, port))
            if !port.starts_with('0')
                && port.len() <= 5
                && port.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (host, port.parse().ok()?)
        }
        Some(_) => return None,
        None => (authority, 443),
    };
    // DNS names only. Reject userinfo, paths, escaped separators, numeric
    // hosts, empty labels and ambiguous alternate address spellings.
    if host.len() > 253
        || !host.contains('.')
        || !host
            .rsplit('.')
            .next()?
            .bytes()
            .all(|b| b.is_ascii_alphabetic())
        || host.split('.').any(|label| {
            !(1..=63).contains(&label.len())
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    Some((authority, host, port))
}
