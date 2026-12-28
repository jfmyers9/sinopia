//! Pin-free input adapters. Coordinates are already in portrait pixels.
//! See the ESP32 guide for the board and Goodix report assumptions.
use super::Event;
use crate::waveshare::{Button, Buttons};
use sinopia_core::{
    Input,
    touch::{self, Gesture},
};

const WIDTH: u16 = 480;
const HEIGHT: u16 = 800;
pub const HOME_HOLD_MS: u64 = 800;

pub fn gesture(g: Gesture) -> Option<Event> {
    match g {
        Gesture::Tap(x, y) | Gesture::Hold(x, y) if x >= WIDTH || y >= HEIGHT => None,
        _ => Some(Event::Touch(g)),
    }
}

pub fn button(b: Button) -> Event {
    Event::Button(b)
}

/// One GT911 contact, no gesture queue. Once a report is ambiguous, wait
/// for a clean release rather than interpreting a surviving finger as a tap.
#[derive(Default)]
pub enum Contact {
    #[default]
    Idle,
    Blocked,
    Home {
        since: u64,
    },
    Tracking {
        id: u8,
        first: (u16, u16),
        last: (u16, u16),
        since: u64,
    },
}

impl Contact {
    /// Status at 0x814e followed by the contact ID and portrait point, if any.
    /// Home (bit 4) emits a tap or hold only on a clean release. Short
    /// presses keep the legacy Back code for Input::from_touch.
    /// A mixed key and point cancels both.
    /// The caller owns the bus, acknowledgement and monotonic clock.
    pub fn report(&mut self, bytes: &[u8], ms: u64) -> Option<Event> {
        self.report_mode(bytes, ms, false)
    }

    /// Preserve both points for short and diagonal handle drags. All
    /// validation and cancellation stays identical to normal page input.
    pub fn report_mode(&mut self, bytes: &[u8], ms: u64, selecting: bool) -> Option<Event> {
        match bytes {
            [status, ..] if status & 0x80 == 0 => return None, // no fresh sample
            [0x80, ..] => {
                return match core::mem::take(self) {
                    Self::Home { since } => Some(if ms.checked_sub(since)? >= HOME_HOLD_MS {
                        Event::HoldHome
                    } else {
                        button(Button::HoldMiddle)
                    }),
                    Self::Tracking {
                        first, last, since, ..
                    } => {
                        let g = touch::classify(
                            WIDTH.into(),
                            HEIGHT.into(),
                            first,
                            last,
                            ms.checked_sub(since)?,
                        );
                        if selecting && !matches!(g, Some(Gesture::Tap(..) | Gesture::Hold(..))) {
                            Some(Event::Drag(first, last))
                        } else {
                            g.and_then(gesture)
                        }
                    }
                    _ => None,
                };
            }
            [0x90, ..] => match self {
                Self::Idle => *self = Self::Home { since: ms },
                Self::Home { since } if ms >= *since => {}
                _ => *self = Self::Blocked,
            },
            [0x81, id, xl, xh, yl, yh, _, _, _, ..] if *id < 16 => {
                let point = (
                    u16::from_le_bytes([*xl, *xh]),
                    u16::from_le_bytes([*yl, *yh]),
                );
                if point.0 >= WIDTH || point.1 >= HEIGHT {
                    *self = Self::Blocked;
                    return None;
                }
                match self {
                    Self::Idle => {
                        *self = Self::Tracking {
                            id: *id,
                            first: point,
                            last: point,
                            since: ms,
                        }
                    }
                    Self::Tracking {
                        id: active,
                        last,
                        since,
                        ..
                    } if active == id && ms >= *since => *last = point,
                    _ => *self = Self::Blocked,
                }
            }
            _ => *self = Self::Blocked,
        }
        None
    }
}

/// Sample the two active-low page contacts every 10 ms. A short press turns
/// or moves focus. Hold Previous for Back or Next for Select (Aa in a book).
/// The two-key tools chord and stable release are handled by Buttons.
pub struct PageKeys {
    buttons: Buttons,
    pressed: Option<Input>,
    samples: u8,
    released: u8,
}

impl Default for PageKeys {
    fn default() -> Self {
        Self {
            buttons: Buttons::for_reader(),
            pressed: None,
            samples: 0,
            released: 0,
        }
    }
}

impl PageKeys {
    /// On a change of controls, cancel any press that began on the old
    /// screen. Four observed release samples already arm the next press.
    pub fn cancel_unreleased(&mut self) {
        if self.released < 4 {
            *self = Self::default();
        }
    }

    pub fn sample(&mut self, left_high: bool, right_high: bool) -> Option<Event> {
        const HOLD: u8 = (800 / Buttons::POLL_MS) as u8 + 1;
        // Convert only a debounced page event. A chord, boot hold or
        // cancelled press must never synthesize Select or Back.
        let key = match self.buttons.sample(!left_high, false, !right_high) {
            Some(Button::Page(input)) if self.pressed == Some(input) && self.samples >= HOLD => {
                Some(match input {
                    Input::Previous => Button::HoldMiddle,
                    Input::Next => Button::Middle,
                })
            }
            key => key,
        };
        if left_high && right_high {
            self.released = self.released.saturating_add(1);
            if self.released == 4 {
                self.pressed = None;
                self.samples = 0;
            }
        } else {
            self.released = 0;
            let pressed = match (left_high, right_high) {
                (false, true) => Some(Input::Previous),
                (true, false) => Some(Input::Next),
                _ => None,
            };
            if self.pressed != pressed {
                self.pressed = pressed;
                self.samples = 0;
            }
            self.samples = self.samples.saturating_add(1);
        }
        key.map(button)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::touch::Direction;

    const DOWN: [u8; 9] = [0x81, 2, 0xdf, 1, 0x1f, 3, 1, 0, 0];

    #[test]
    fn portrait_edges_hold_and_swipe_on_release_only() {
        assert!(gesture(Gesture::Tap(480, 0)).is_none());
        assert!(gesture(Gesture::Hold(0, 800)).is_none());
        let mut input = Contact::default();
        for (duration, expected) in [
            (499, Gesture::Tap(479, 799)),
            (500, Gesture::Hold(479, 799)),
        ] {
            assert!(input.report(&DOWN, 0).is_none());
            assert!(input.report(&[0], 100).is_none());
            assert!(
                matches!(input.report(&[0x80], duration), Some(Event::Touch(g)) if g == expected)
            );
            assert!(input.report(&[0x80], duration).is_none());
        }
        let mut moved = DOWN;
        moved[3] = 0;
        assert!(input.report(&DOWN, 0).is_none());
        assert!(input.report(&moved, 50).is_none());
        assert!(matches!(
            input.report(&[0x80], 60),
            Some(Event::Touch(Gesture::Swipe(Direction::Left)))
        ));
    }

    #[test]
    fn home_waits_for_a_clean_release_and_cancels_overlapping_contacts() {
        let mut input = Contact::default();
        for packet in [[0x90], [0], [0x90]] {
            assert_eq!(input.report(&packet, 10), None);
        }
        assert_eq!(input.report(&[0x80], 809), Some(button(Button::HoldMiddle)));
        assert_eq!(input.report(&[0x80], 810), None);
        for ms in [1000, 1799, 1800] {
            assert_eq!(input.report(&[0x90], ms), None);
        }
        assert_eq!(input.report(&[0x80], 1800), Some(Event::HoldHome));
        assert_eq!(input.report(&[0x80], 1801), None);
        assert_eq!(input.report(&[0x90], 2000), None);
        assert_eq!(input.report(&[0x80], 1999), None);
        for packet in [&[0x90][..], &DOWN, &[0x90], &[0x80]] {
            assert_eq!(input.report(packet, 1020), None);
        }
    }

    #[test]
    fn malformed_or_ambiguous_contacts_need_clean_release() {
        let mut input = Contact::default();
        for bad in [
            &[][..],
            &[0x81],
            &[0x82],
            &[0x90],
            &[0x81, 3, 1, 0, 0, 0, 0, 0, 0],
            &[0x81, 2, 0xe0, 1, 0, 0, 0, 0, 0],
            &[0x81, 2, 0, 0, 0x20, 3, 0, 0, 0],
        ] {
            for packet in [&DOWN[..], bad, &DOWN, &[0x80]] {
                assert!(input.report(packet, 100).is_none());
            }
        }
        assert!(input.report(&DOWN, 100).is_none());
        assert!(input.report(&[0x80], 99).is_none());
    }

    #[test]
    fn active_low_page_keys_ignore_boot_hold_and_bounce() {
        let mut keys = PageKeys::default();
        for (left, right, expected) in [(false, true, Input::Previous), (true, false, Input::Next)]
        {
            for _ in 0..8 {
                assert!(keys.sample(left, right).is_none());
            }
            for _ in 0..4 {
                assert!(keys.sample(true, true).is_none());
            }
            for _ in 0..3 {
                assert!(keys.sample(left, right).is_none());
            }
            for _ in 0..4 {
                assert!(keys.sample(true, true).is_none());
            }
            for _ in 0..10 {
                assert!(keys.sample(left, right).is_none());
            }
            for _ in 0..3 {
                assert!(keys.sample(true, true).is_none());
            }
            assert!(
                matches!(keys.sample(true, true), Some(Event::Button(Button::Page(i))) if i == expected)
            );
            keys = PageKeys::default();
        }
    }
}
