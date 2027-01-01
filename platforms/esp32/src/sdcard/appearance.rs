//! X4 reading defaults and explicit book overrides. The editor only produces
//! a draft. The caller reflows and acknowledges presentation before saving.
use crate::{
    waveshare::{Button, SIZES},
    x4::{Event, menu::Rect},
};
use sinopia_core::{
    IndentMode, Input, LayoutOptions, TextStyle,
    controls::{
        TypeCatalog, TypeSettings,
        type_draft::{Bounds, Field as Setting, TypeDraft},
    },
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
    fn typography(self) -> TypeDraft {
        TypeDraft {
            settings: self.settings,
            layout: self.layout,
            justified: self.justified,
        }
    }

    fn default_layout() -> LayoutOptions {
        LayoutOptions {
            indent_mode: IndentMode::Auto,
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
    Type(Setting),
    Secondary,
    PageMode,
    BookSpacing,
    QuickWeight,
    ClearLayout,
    ShowPreview,
}

use Field::*;
use Setting::*;

// Keep the familiar five chords from Size to Install / Use defaults.
// Touch controls share their bounds with the renderer.
const ROWS: [(Field, usize); 5] = [
    (Type(Size), 224),
    (Type(Face), 160),
    (Type(Margin), 416),
    (Type(Gap), 352),
    (Type(Alignment), 480),
];
const ADVANCED: [(Field, usize); 9] = [
    (Type(Left), 128),
    (Type(Right), 192),
    (Type(Top), 256),
    (Type(Bottom), 320),
    (Type(ParagraphGap), 384),
    (Type(Indent), 448),
    (Type(Weight), 512),
    (Type(Hyphens), 576),
    (BookSpacing, 640),
];
const MODE: usize = 544;
const SWITCH: usize = 608;
const SECONDARY: usize = 672;
const HALF: usize = 26;
const FONT_ROWS: usize = 8;
const SMALLER: Rect = Rect(24, 712, 66, 72);
const LARGER: Rect = Rect(182, 712, 66, 72);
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
        && match layout.indent_mode {
            IndentMode::Auto => layout.indent == 0,
            IndentMode::Fixed => layout.indent <= MAX_INDENT,
            IndentMode::Publisher => false,
        }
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
    pub(crate) fn new(mut prefs: Preferences, book: bool) -> Self {
        // A failed X4 reflow can leave the basic device layout active.
        // The X4 editor exposes only Auto and fixed pixel values.
        if prefs.layout.indent_mode == IndentMode::Publisher {
            prefs.layout.indent_mode = if prefs.layout.indent == 0 {
                IndentMode::Auto
            } else {
                IndentMode::Fixed
            };
        }
        Self {
            draft: prefs,
            book,
            focus: Type(Size),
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
            self.focus = Type(Left);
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
                Event::Button(Button::Page(key)) => {
                    self.adjust_type(Setting::Size, key == Input::Next, catalog)
                }
                Event::Touch(Gesture::Tap(x, y))
                    if SMALLER.contains(x, y) || LARGER.contains(x, y) =>
                {
                    self.adjust_type(Setting::Size, LARGER.contains(x, y), catalog)
                }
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
            Event::Button(Button::Middle) if self.focus == ShowPreview => {
                self.preview = true;
                Action::Redraw
            }
            Event::Button(Button::Middle) if matches!(self.focus, Secondary | ClearLayout) => {
                self.secondary()
            }
            Event::Button(Button::Middle) if self.advanced() => {
                self.focus = Type(Size);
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
                    None if self.focus == ClearLayout => ShowPreview,
                    None if self.focus == ShowPreview => Type(Size),
                    None if self.advanced() => ClearLayout,
                    None if matches!(self.focus, PageMode | QuickWeight) => Type(Left),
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
                        self.focus = Type(Size);
                        return Action::Redraw;
                    }
                    return Action::Apply(self.draft);
                }
                if !self.advanced() {
                    if row(SWITCH).contains(x, y) {
                        self.focus = Type(Left);
                        return Action::Redraw;
                    }
                    if (self.book || self.usb) && row(SECONDARY).contains(x, y) {
                        return self.secondary();
                    }
                    if row(160).contains(x, y) && catalog.font_count() > 0 {
                        self.focus = Type(Face);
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
                        BookSpacing | PageMode | Type(Alignment) | Type(Weight) | QuickWeight
                        | Type(Hyphens) => choices(cy),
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

    fn adjust_type(&mut self, field: Setting, right: bool, catalog: &dyn TypeCatalog) -> Action {
        let mut draft = self.draft.typography();
        let bounds = Bounds {
            min_size: *SIZES.start(),
            max_size: *SIZES.end(),
            margin: MAX_MARGIN,
            gap: MAX_GAP,
            indent: MAX_INDENT,
        };
        if !draft.adjust(field, right, catalog, bounds) {
            return Action::None;
        }
        self.draft.settings = draft.settings;
        self.draft.layout = draft.layout;
        self.draft.justified = draft.justified;
        Action::Redraw
    }

    fn adjust(&mut self, field: Field, right: bool, catalog: &dyn TypeCatalog) -> Action {
        let before = (self.focus, self.draft);
        self.focus = field;
        match field {
            PageMode => self.draft.quiet = right,
            BookSpacing => self.draft.layout.ignore_publisher_spacing = !right,
            // Auto sits one step below explicit zero. Keep the normal pixel
            // stepper for every other adjustment.
            Type(Indent) if self.draft.layout.indent_mode == IndentMode::Auto => {
                if right {
                    self.draft.layout.indent_mode = IndentMode::Fixed;
                }
            }
            Type(Indent) if !right && self.draft.layout.indent == 0 => {
                self.draft.layout.indent_mode = IndentMode::Auto;
            }
            Secondary | ClearLayout | ShowPreview => return Action::None,
            QuickWeight => {
                self.adjust_type(Weight, right, catalog);
            }
            Type(setting) => {
                self.adjust_type(setting, right, catalog);
            }
        }
        if before == (self.focus, self.draft) {
            Action::None
        } else {
            Action::Redraw
        }
    }
}
