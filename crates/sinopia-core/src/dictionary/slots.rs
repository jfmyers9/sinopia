//! Selection for hosts that publish up to four numbered dictionary sets.
//! Slots are zero-based. Only hosts know how to probe or open their backing files.
use crate::controls::Command;

/// A single visit uses one snapshot. Never redirect a missing or failed source
/// to another slot. Retry by probing again on the next visit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum SlotSelection {
    Missing,
    Open(u8),
    Choose(SlotPicker),
}

impl SlotSelection {
    pub const CAPACITY: usize = 4;

    /// Ask about each publication marker once, in slot order. A damaged set
    /// with a marker must remain selectable so its error belongs to that set.
    /// Do not validate index records or open definitions here.
    pub fn probe(mut published: impl FnMut(usize) -> bool) -> Self {
        let mut picker = SlotPicker {
            indices: [0; Self::CAPACITY],
            count: 0,
            focus: 0,
        };
        for index in 0..Self::CAPACITY {
            if published(index) {
                picker.indices[usize::from(picker.count)] = index as u8;
                picker.count += 1;
            }
        }
        match picker.slots() {
            [] => Self::Missing,
            &[only] => Self::Open(only),
            _ => Self::Choose(picker),
        }
    }
}

/// Only constructed for two or more choices. Rows are dense even when the
/// installed slots are sparse. No paths, handles, or borrowed labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotPicker {
    indices: [u8; SlotSelection::CAPACITY],
    count: u8,
    focus: u8,
}

impl SlotPicker {
    pub fn slots(&self) -> &[u8] {
        &self.indices[..usize::from(self.count)]
    }

    pub fn focus(&self) -> usize {
        usize::from(self.focus)
    }

    /// A hit must refer to a visible row. Ignore stale or out-of-range taps.
    pub fn focus_row(&mut self, row: usize) -> bool {
        if row >= self.slots().len() {
            return false;
        }
        self.focus = row as u8;
        true
    }

    /// Navigation clamps at the ends. The enclosing modal owns dismissal.
    pub fn command(mut self, key: Command) -> SlotSelection {
        match key {
            Command::Up => self.focus = self.focus.saturating_sub(1),
            Command::Down => self.focus = (self.focus + 1).min(self.count - 1),
            Command::Select => return SlotSelection::Open(self.indices[self.focus()]),
            _ => {}
        }
        SlotSelection::Choose(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Input;
    use Command::{Down, Select, Up};
    use SlotSelection::{Choose, Missing, Open};

    #[test]
    fn every_publication_pattern_probes_once_and_keeps_original_slot_numbers() {
        assert!(size_of::<SlotSelection>() <= 8);
        for mask in 0u8..16 {
            let mut probes = 0;
            let selection = SlotSelection::probe(|index| {
                assert_eq!(index, probes);
                probes += 1;
                mask & (1 << index) != 0
            });
            assert_eq!(probes, 4);
            let expected: alloc::vec::Vec<u8> = (0..4).filter(|i| mask & (1 << i) != 0).collect();
            match expected.as_slice() {
                [] => assert_eq!(selection, Missing),
                &[only] => assert_eq!(selection, Open(only)),
                slots => {
                    let Choose(mut picker) = selection else {
                        panic!("expected chooser for {mask:04b}");
                    };
                    assert_eq!(picker.slots(), slots);
                    assert_eq!(picker.focus(), 0);
                    assert_eq!(picker.command(Up), selection);
                    for (row, &slot) in slots.iter().enumerate() {
                        assert_eq!(picker.focus(), row);
                        assert_eq!(picker.command(Select), Open(slot));
                        let Choose(next) = picker.command(Down) else {
                            panic!("moving focus must never open a source");
                        };
                        picker = next;
                    }
                    assert_eq!(picker.focus(), slots.len() - 1);
                    assert_eq!(picker.command(Down), Choose(picker));
                }
            }
        }
    }

    #[test]
    fn taps_and_buttons_share_focus_and_invalid_input_keeps_the_selection() {
        let Choose(mut picker) = SlotSelection::probe(|i| i == 1 || i == 3) else {
            unreachable!()
        };
        let first = picker;
        assert!(picker.focus_row(1));
        assert_eq!(picker.command(Select), Open(3));
        for stale in [2, 3, 256, usize::MAX] {
            assert!(!picker.focus_row(stale));
            assert_eq!(picker.command(Select), Open(3));
        }
        for key in [Command::Turn(Input::Next), Command::Menu, Command::Back] {
            assert_eq!(picker.command(key), Choose(picker));
        }
        assert_eq!(picker.command(Up), Choose(first));
        assert!(picker.focus_row(0));
        assert_eq!(picker.command(Select), Open(1));
    }
}
