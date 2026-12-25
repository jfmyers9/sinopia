//! X4 reading defaults and explicit book overrides. The editor only produces
//! a draft. The caller reflows and acknowledges presentation before saving.
use crate::{
    waveshare::{Button, SIZES},
    x4::Event,
};
use sinopia_core::{
    Input, TextStyle,
    controls::{TypeCatalog, TypeSettings},
    touch::Gesture,
};

mod draw;
mod layout;
pub(super) use layout::open;
pub(crate) use layout::{catalog, defaults};
mod records;
pub(crate) use records::{load, overrides, reset, store};
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Preferences {
    pub settings: TypeSettings,
    pub justified: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    None,
    Redraw,
    Cancel,
    Apply(Preferences),
    Reset,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Field {
    Size,
    Face,
    Margin,
    Gap,
    Alignment,
    Defaults,
}

use Field::*;

// Retain the X4 Aa hitboxes, including Apply and Cancel. Only the outer
// buttons edit a setting. Captions and gutters are inert.
const ROWS: [(Field, usize); 5] = [
    (Size, 304),
    (Face, 352),
    (Margin, 400),
    (Gap, 448),
    (Alignment, 256),
];
const APPLY: usize = 496;
const CANCEL: usize = 544;
const RESET: usize = 628;
const LEFT: usize = 56;
const RIGHT: usize = 424;
const STEP: usize = 104;
const HALF: usize = 21;

// Even at the largest size leave room for two wide glyphs and a line
// above the reading footer. The actual layout is validated on reflow.
const MAX_MARGIN: u16 = 160;
const MAX_GAP: u16 = 128;

fn valid(style: TextStyle) -> bool {
    SIZES.contains(&style.font_size) && style.margin <= MAX_MARGIN && style.line_gap <= MAX_GAP
}

pub(crate) struct Editor {
    draft: Preferences,
    book: bool,
    focus: Field,
}

impl Editor {
    pub(crate) fn new(prefs: Preferences, book: bool) -> Self {
        Self {
            draft: prefs,
            book,
            focus: Size,
        }
    }

    pub(crate) fn input(&mut self, event: Event, catalog: &dyn TypeCatalog) -> Action {
        match event {
            Event::Button(Button::HoldMiddle) => Action::Cancel,
            Event::Button(Button::Middle) if self.focus == Defaults => Action::Reset,
            Event::Button(Button::Middle) => Action::Apply(self.draft),
            Event::Button(Button::Tools) => {
                self.focus = match self.focus {
                    Size => Face,
                    Face => Margin,
                    Margin => Gap,
                    Gap => Alignment,
                    Alignment if self.book => Defaults,
                    Alignment | Defaults => Size,
                };
                Action::Redraw
            }
            Event::Button(Button::Page(key)) => {
                self.adjust(self.focus, key == Input::Next, catalog)
            }
            Event::Touch(Gesture::Tap(x, y)) => {
                let (x, y) = (usize::from(x), usize::from(y));
                let hit = |cy: usize| (cy - HALF..cy + HALF).contains(&y);
                if !(LEFT..RIGHT).contains(&x) {
                    return Action::None;
                }
                if hit(APPLY) {
                    return Action::Apply(self.draft);
                }
                if hit(CANCEL) {
                    return Action::Cancel;
                }
                if self.book && hit(RESET) {
                    return Action::Reset;
                }
                if !(LEFT + STEP..RIGHT - STEP).contains(&x)
                    && let Some(&(field, _)) = ROWS.iter().find(|(_, cy)| hit(*cy))
                {
                    return self.adjust(field, x >= RIGHT - STEP, catalog);
                }
                Action::None
            }
            _ => Action::None,
        }
    }

    fn adjust(&mut self, field: Field, right: bool, catalog: &dyn TypeCatalog) -> Action {
        let before = (self.focus, self.draft);
        self.focus = field;
        let step = |n: u16, min, max| {
            if right {
                n.saturating_add(1)
            } else {
                n.saturating_sub(1)
            }
            .clamp(min, max)
        };
        let TypeSettings { font, style } = &mut self.draft.settings;
        match field {
            Size => {
                let size = step(style.font_size, *SIZES.start(), *SIZES.end());
                *style = catalog.resized(*style, size);
            }
            Face => {
                let count = catalog.font_count();
                if count > 1 {
                    *font = if right {
                        font.saturating_add(1) % count
                    } else {
                        font.checked_sub(1).unwrap_or(count - 1)
                    };
                }
            }
            Margin => style.margin = step(style.margin, 0, MAX_MARGIN),
            Gap => style.line_gap = step(style.line_gap, 0, MAX_GAP),
            Alignment => self.draft.justified = !self.draft.justified,
            Defaults => return Action::None,
        }
        if before == (self.focus, self.draft) {
            Action::None
        } else {
            Action::Redraw
        }
    }
}
