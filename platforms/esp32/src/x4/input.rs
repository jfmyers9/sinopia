//! Pin-free input adapters. Coordinates are already in portrait pixels.
//! See the ESP32 guide for the board and Goodix report assumptions.
use super::Event;
use crate::waveshare::{Button, Buttons};
use sinopia_core::touch::{self, Gesture};

const WIDTH: u16 = 480;
const HEIGHT: u16 = 800;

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
    Tracking {
        id: u8,
        first: (u16, u16),
        last: (u16, u16),
        since: u64,
    },
}

impl Contact {
    /// Status at 0x814e followed by the first eight-byte contact, if any.
    /// The caller owns the bus, acknowledgement and monotonic clock.
    pub fn report(&mut self, bytes: &[u8], ms: u64) -> Option<Event> {
        match bytes {
            [status, ..] if status & 0x80 == 0 => return None, // no fresh sample
            [0x80, ..] => {
                if let Self::Tracking {
                    first, last, since, ..
                } = core::mem::take(self)
                {
                    return touch::classify(
                        WIDTH.into(),
                        HEIGHT.into(),
                        first,
                        last,
                        ms.checked_sub(since)?,
                    )
                    .and_then(gesture);
                }
            }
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

/// Sample the two active-low page contacts every 10 ms. Reuse the reader's
/// stable release rule. Power and capacitive Home are not page contacts.
pub struct PageKeys(Buttons);

impl Default for PageKeys {
    fn default() -> Self {
        Self(Buttons::for_reader())
    }
}

impl PageKeys {
    pub fn sample(&mut self, left_high: bool, right_high: bool) -> Option<Event> {
        self.0.sample(!left_high, false, !right_high).map(button)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::{Input, touch::Direction};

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
