//! X4 reading defaults and explicit book overrides. The editor only produces
//! a draft. The caller reflows and acknowledges presentation before saving.
use crate::{
    waveshare::{Button, SIZES},
    x4::{Event, menu::Rect},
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
    fn default_layout() -> LayoutOptions {
        LayoutOptions {
            hyphenate: true,
            ..LayoutOptions::default()
        }
    }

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
    QuickWeight,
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

// Keep the familiar five chords from Size to Install / Use defaults.
// Touch controls share their bounds with the renderer.
const ROWS: [(Field, usize); 5] = [
    (Size, 224),
    (Face, 160),
    (Margin, 416),
    (Gap, 352),
    (Alignment, 480),
];
const ADVANCED: [(Field, usize); 8] = [
    (Left, 128),
    (Right, 192),
    (Top, 256),
    (Bottom, 320),
    (ParagraphGap, 384),
    (Indent, 448),
    (Weight, 512),
    (Hyphens, 576),
];
const MODE: usize = 544;
const SWITCH: usize = 608;
const SECONDARY: usize = 672;
const HALF: usize = 26;
const FONT_ROWS: usize = 8;
const PREVIEW: Rect = Rect(326, 10, 130, 56);
const LEFT_BUTTON: Rect = Rect(24, 712, 208, 72);
const RIGHT_BUTTON: Rect = Rect(248, 712, 208, 72);
fn row(y: usize) -> Rect {
    Rect(24, y - HALF, 432, HALF * 2)
}
fn choices(y: usize) -> [Rect; 2] {
    [
        Rect(168, y - HALF, 140, HALF * 2),
        Rect(316, y - HALF, 140, HALF * 2),
    ]
}
fn steps(y: usize) -> [Rect; 2] {
    [
        Rect(208, y - HALF, 64, HALF * 2),
        Rect(392, y - HALF, 64, HALF * 2),
    ]
}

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
    preview: bool,
    picker: Option<usize>,
}

impl Editor {
    pub(crate) fn new(prefs: Preferences, book: bool) -> Self {
        Self {
            draft: prefs,
            book,
            focus: Size,
            usb: false,
            preview: false,
            picker: None,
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
            self.draft.layout = Preferences::default_layout();
            self.focus = Left;
            Action::Redraw
        } else if self.book {
            Action::Reset
        } else {
            Action::Install
        }
    }

    pub(crate) fn input(&mut self, event: Event, catalog: &dyn TypeCatalog) -> Action {
        if self.preview {
            return match event {
                Event::Touch(Gesture::Tap(..)) | Event::Button(_) => {
                    self.preview = false;
                    Action::Redraw
                }
                _ => Action::None,
            };
        }
        if let Some(index) = self.picker {
            return self.pick(event, index, catalog.font_count());
        }
        match event {
            Event::Button(Button::HoldMiddle) => Action::Cancel,
            Event::Button(Button::Middle) if matches!(self.focus, Secondary | ClearLayout) => {
                self.secondary()
            }
            Event::Button(Button::Middle) if self.advanced() => {
                self.focus = Size;
                Action::Redraw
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
                    None if matches!(self.focus, PageMode | QuickWeight) => Left,
                    None if self.focus != Secondary && (self.book || self.usb) => Secondary,
                    None => PageMode,
                };
                Action::Redraw
            }
            Event::Button(Button::Page(key)) => {
                self.adjust(self.focus, key == Input::Next, catalog)
            }
            Event::Touch(Gesture::Tap(x, y)) => {
                if PREVIEW.contains(x, y) {
                    self.preview = true;
                    return Action::Redraw;
                }
                if LEFT_BUTTON.contains(x, y) {
                    return if self.advanced() {
                        self.secondary()
                    } else {
                        Action::Cancel
                    };
                }
                if RIGHT_BUTTON.contains(x, y) {
                    if self.advanced() {
                        self.focus = Size;
                        return Action::Redraw;
                    }
                    return Action::Apply(self.draft);
                }
                if !self.advanced() {
                    if row(SWITCH).contains(x, y) {
                        self.focus = Left;
                        return Action::Redraw;
                    }
                    if (self.book || self.usb) && row(SECONDARY).contains(x, y) {
                        return self.secondary();
                    }
                    if row(160).contains(x, y) && catalog.font_count() > 0 {
                        self.focus = Face;
                        self.picker = Some(self.draft.settings.font);
                        return Action::Redraw;
                    }
                }
                for &(field, cy) in self
                    .rows()
                    .iter()
                    .chain(&[(PageMode, MODE), (QuickWeight, 288)])
                {
                    if !row(cy).contains(x, y) {
                        continue;
                    }
                    let options = match field {
                        PageMode | QuickWeight if self.advanced() => break,
                        PageMode | Alignment | Weight | QuickWeight | Hyphens => choices(cy),
                        _ => steps(cy),
                    };
                    if let Some(side) = options.iter().position(|rect| rect.contains(x, y)) {
                        return self.adjust(field, side == 1, catalog);
                    }
                    break;
                }
                Action::None
            }
            _ => Action::None,
        }
    }
    fn pick(&mut self, event: Event, index: usize, count: usize) -> Action {
        let start = index / FONT_ROWS * FONT_ROWS;
        let mut highlight = index;
        let choose = match event {
            Event::Button(Button::Page(k)) => {
                highlight = if k == Input::Next {
                    (index + 1).min(count.saturating_sub(1))
                } else {
                    index.saturating_sub(1)
                };
                None
            }
            Event::Button(Button::Middle) => Some(index),
            Event::Button(Button::HoldMiddle) => {
                self.picker = None;
                return Action::Redraw;
            }
            Event::Touch(Gesture::Tap(x, y)) => {
                if PREVIEW.contains(x, y) {
                    self.picker = None;
                    return Action::Redraw;
                }
                if LEFT_BUTTON.contains(x, y) && start > 0 {
                    highlight = start - FONT_ROWS
                }
                if RIGHT_BUTTON.contains(x, y) && start + FONT_ROWS < count {
                    highlight = start + FONT_ROWS
                }
                Rect(24, 88, 432, FONT_ROWS * 76)
                    .contains(x, y)
                    .then(|| start + (usize::from(y) - 88) / 76)
            }
            _ => None,
        };
        if let Some(n) = choose
            && n < count
        {
            self.draft.settings.font = n;
            self.picker = None;
            Action::Redraw
        } else if highlight != index {
            self.picker = Some(highlight);
            Action::Redraw
        } else {
            Action::None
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
            Alignment => self.draft.justified = right,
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
            QuickWeight | Weight => layout.bold = right,
            Hyphens => layout.hyphenate = right,
            Secondary | ClearLayout => return Action::None,
        }
        if before == (self.focus, self.draft) {
            Action::None
        } else {
            Action::Redraw
        }
    }
}
