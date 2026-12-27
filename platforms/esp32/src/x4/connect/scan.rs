//! One user-initiated scan. Retain up to 18 unique, keyboard-compatible
//! SSIDs, in signal order. No radio identifiers or signal history.
use super::{Action, Button, Event, Form, Gesture, Input, Rect, Value, Vec};

const ROWS: usize = 6;
const MAX: usize = ROWS * 3;
pub(super) const MANUAL: Rect = Rect(20, 620, 440, 64);
pub(super) const AGAIN: Rect = Rect(20, 700, 214, 64);
pub(super) const BACK: Rect = Rect(246, 700, 214, 64);
pub(super) const PREV: Rect = Rect(20, 544, 126, 58);
pub(super) const NEXT: Rect = Rect(334, 544, 126, 58);

pub(super) fn row(index: usize) -> Rect {
    Rect(20, 90 + index * 75, 440, 70)
}

#[derive(Default)]
pub struct Networks(Vec<Value>);

impl Networks {
    pub(in crate::x4) fn names(&self) -> impl ExactSizeIterator<Item = &str> {
        self.0.iter().map(Value::text)
    }

    pub(in crate::x4) fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.0.retain(|value| keep(value.text()));
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.0.iter().any(|value| value.text() == name)
    }

    /// Input is the name without the terminating NUL. Skip names we
    /// cannot show faithfully. Preserve case and internal spaces.
    pub fn add(&mut self, name: &[u8]) -> std::io::Result<()> {
        if self.0.len() == MAX
            || !(1..=32).contains(&name.len())
            || !name.iter().all(|b| (32..=126).contains(b))
            || name.iter().all(|b| *b == b' ')
            || self.0.iter().any(|v| v.0 == name)
        {
            return Ok(());
        }
        let mut value = Value::default();
        value
            .0
            .try_reserve_exact(name.len())
            .map_err(|_| std::io::ErrorKind::OutOfMemory)?;
        self.0
            .try_reserve_exact(1)
            .map_err(|_| std::io::ErrorKind::OutOfMemory)?;
        value.0.extend_from_slice(name);
        self.0.push(value);
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Picker {
    names: Networks,
    focus: usize,
    pub pending: bool,
    pub failed: bool,
}

impl Picker {
    pub fn page(&self) -> usize {
        self.focus.min(self.names.0.len().saturating_sub(1)) / ROWS
    }

    pub fn pages(&self) -> usize {
        self.names.0.len().div_ceil(ROWS)
    }

    pub fn visible(&self) -> &[Value] {
        let first = self.page() * ROWS;
        &self.names.0[first..(first + ROWS).min(self.names.0.len())]
    }

    pub fn selected(&self, row: usize) -> bool {
        self.focus == self.page() * ROWS + row
    }

    pub fn manual(&self) -> bool {
        self.focus == self.names.0.len()
    }

    pub fn back(&self) -> bool {
        self.pending || self.focus == self.names.0.len() + 2
    }

    pub fn again(&self) -> bool {
        self.focus == self.names.0.len() + 1
    }
}

impl Form {
    pub(crate) fn enable_discovery(&mut self) {
        self.discovery = true;
    }

    pub(crate) fn scanning(&self) -> bool {
        self.picker.as_ref().is_some_and(|p| p.pending)
    }

    pub(crate) fn finish_scan(&mut self, networks: Option<Networks>) {
        if self.scanning() {
            self.picker = Some(Picker {
                failed: networks.is_none(),
                names: networks.unwrap_or_default(),
                ..Picker::default()
            });
        }
    }

    pub(super) fn scan(&mut self) -> Action {
        self.focus = 0;
        self.picker = Some(Picker {
            pending: true,
            ..Picker::default()
        });
        Action::Scan
    }

    pub(super) fn choose(&mut self, event: Event) -> Action {
        let p = self.picker.as_mut().expect("network picker");
        let len = p.names.0.len();
        let index = match event {
            Event::Button(Button::HoldMiddle) => len + 2,
            Event::Button(Button::Middle) if p.pending => len + 2,
            Event::Button(Button::Middle) => p.focus,
            Event::Button(Button::Page(input)) if !p.pending => {
                p.focus = match input {
                    Input::Previous => (p.focus + len + 2) % (len + 3),
                    Input::Next => (p.focus + 1) % (len + 3),
                };
                return Action::Redraw;
            }
            Event::Touch(Gesture::Tap(x, y)) if BACK.hit(x, y) => len + 2,
            Event::Touch(Gesture::Tap(x, y)) if MANUAL.hit(x, y) => len,
            Event::Touch(Gesture::Tap(x, y)) if !p.pending => {
                if AGAIN.hit(x, y) {
                    return self.scan();
                }
                if p.pages() > 1 && (PREV.hit(x, y) || NEXT.hit(x, y)) {
                    let delta = if PREV.hit(x, y) { p.pages() - 1 } else { 1 };
                    p.focus = ((p.page() + delta) % p.pages()) * ROWS;
                    return Action::Redraw;
                }
                let Some(i) = (0..p.visible().len()).find(|i| row(*i).hit(x, y)) else {
                    return Action::None;
                };
                p.page() * ROWS + i
            }
            _ => return Action::None,
        };
        if index < len {
            let name = p.names.0.swap_remove(index);
            self.commit_wifi_name(name);
            self.focus = 1;
        } else if index == len + 1 {
            return self.scan();
        }
        self.picker = None;
        if index == len {
            return self.open_editor(0);
        }
        Action::Redraw
    }

    pub(super) fn commit_wifi_name(&mut self, name: Value) {
        if !self.values[0].0.is_empty() && name.0 != self.values[0].0 {
            self.values[1].truncate(0);
            self.recalled[1] = false;
            if self.mode == super::Mode::Network {
                self.saved = false;
            }
        }
        self.values[0] = name;
    }
}
