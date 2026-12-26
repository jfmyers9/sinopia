//! X4 reading defaults and explicit book overrides. The editor only produces
//! a draft. The caller reflows and acknowledges presentation before saving.
use crate::{
    waveshare::{Button, SIZES},
    x4::Event,
};
use sinopia_core::{
    Input, LayoutOptions, TextStyle,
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
    pub layout: LayoutOptions,
    pub quiet: bool,
}

impl Preferences {
    pub(crate) fn page_label(&self) -> &'static str {
        if self.quiet {
            "Quiet page"
        } else {
            "Book page"
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    None,
    Redraw,
    Cancel,
    Apply(Preferences),
    Reset,
    Install,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Field {
    Size,
    Face,
    Margin,
    Gap,
    Alignment,
    Secondary,
    PageMode,
    Left,
    Right,
    Top,
    Bottom,
    ParagraphGap,
    Indent,
    Weight,
    Hyphens,
    ClearLayout,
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
const ADVANCED: [(Field, usize); 8] = [
    (Left, 112),
    (Right, 160),
    (Top, 208),
    (Bottom, 256),
    (ParagraphGap, 304),
    (Indent, 352),
    (Weight, 400),
    (Hyphens, 448),
];
const MODE: usize = 78;
const MODE_WIDTH: usize = 176;
const SWITCH: usize = 136;
const BACK: usize = 54;
const APPLY: usize = 496;
const CANCEL: usize = 544;
const SECONDARY: usize = 628;
const LEFT: usize = 56;
const RIGHT: usize = 424;
const STEP: usize = 104;
const HALF: usize = 21;

// Even at the largest size leave room for two wide glyphs and a line
// above the reading footer. The actual layout is validated on reflow.
const MAX_MARGIN: u16 = 160;
const MAX_GAP: u16 = 128;
const MAX_INDENT: u16 = 96;

fn valid_layout(layout: LayoutOptions) -> bool {
    [layout.left, layout.right, layout.top, layout.bottom]
        .into_iter()
        .flatten()
        .all(|px| px <= MAX_MARGIN)
        && layout.paragraph_gap <= MAX_GAP
        && layout.indent <= MAX_INDENT
}

fn valid(style: TextStyle) -> bool {
    SIZES.contains(&style.font_size) && style.margin <= MAX_MARGIN && style.line_gap <= MAX_GAP
}

pub(crate) struct Editor {
    draft: Preferences,
    book: bool,
    focus: Field,
    usb: bool,
}

impl Editor {
    pub(crate) fn new(prefs: Preferences, book: bool) -> Self {
        Self {
            draft: prefs,
            book,
            focus: Size,
            usb: false,
        }
    }

    pub(crate) fn with_usb(mut self, enabled: bool) -> Self {
        self.usb = enabled && !self.book;
        self
    }

    fn advanced(&self) -> bool {
        self.focus == ClearLayout || ADVANCED.iter().any(|&(field, _)| field == self.focus)
    }

    fn rows(&self) -> &[(Field, usize)] {
        if self.advanced() { &ADVANCED } else { &ROWS }
    }

    fn secondary(&mut self) -> Action {
        if self.advanced() {
            self.draft.layout = LayoutOptions::default();
            self.focus = Left;
            Action::Redraw
        } else if self.book {
            Action::Reset
        } else {
            Action::Install
        }
    }

    pub(crate) fn input(&mut self, event: Event, catalog: &dyn TypeCatalog) -> Action {
        match event {
            Event::Button(Button::HoldMiddle) => Action::Cancel,
            Event::Button(Button::Middle) if matches!(self.focus, Secondary | ClearLayout) => {
                self.secondary()
            }
            Event::Button(Button::Middle) => Action::Apply(self.draft),
            Event::Button(Button::Tools) => {
                // Keep five chords to USB / book reset. Then cycle through
                // the page mode and into the advanced fields.
                let mut rows = self.rows().iter();
                rows.find(|&&(field, _)| field == self.focus);
                self.focus = match rows.next() {
                    Some(&(field, _)) => field,
                    None if self.focus == ClearLayout => Size,
                    None if self.advanced() => ClearLayout,
                    None if self.focus == PageMode => Left,
                    None if self.focus != Secondary && (self.book || self.usb) => Secondary,
                    None => PageMode,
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
                if !self.advanced() && hit(MODE) {
                    if !(LEFT + MODE_WIDTH..RIGHT - MODE_WIDTH).contains(&x) {
                        return self.adjust(PageMode, x >= RIGHT - MODE_WIDTH, catalog);
                    }
                    return Action::None;
                }
                if hit(if self.advanced() { BACK } else { SWITCH }) {
                    self.focus = if self.advanced() { Size } else { Left };
                    return Action::Redraw;
                }
                if (self.advanced() || self.book || self.usb) && hit(SECONDARY) {
                    return self.secondary();
                }
                if !(LEFT + STEP..RIGHT - STEP).contains(&x)
                    && let Some(&(field, _)) = self.rows().iter().find(|(_, cy)| hit(*cy))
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
        let layout = &mut self.draft.layout;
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
            PageMode => self.draft.quiet = right,
            Left | Right | Top | Bottom => {
                let edge = match field {
                    Left => &mut layout.left,
                    Right => &mut layout.right,
                    Top => &mut layout.top,
                    _ => &mut layout.bottom,
                };
                // Stepping back to the shared margin restores inheritance.
                let px = step(edge.unwrap_or(style.margin), 0, MAX_MARGIN);
                *edge = (px != style.margin).then_some(px);
            }
            ParagraphGap => layout.paragraph_gap = step(layout.paragraph_gap, 0, MAX_GAP),
            Indent => layout.indent = step(layout.indent, 0, MAX_INDENT),
            Weight => layout.bold = !layout.bold,
            Hyphens => layout.hyphenate = !layout.hyphenate,
            Secondary | ClearLayout => return Action::None,
        }
        if before == (self.focus, self.draft) {
            Action::None
        } else {
            Action::Redraw
        }
    }
}
