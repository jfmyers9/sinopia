//! Touch Aa sheet. All targets use the same 1200 × 1600 space as the shelf.
//! The live excerpt and the controls share the panel's single Gray8 frame.
use crate::{
    Event,
    filesystem::touch_ui::canvas::{Canvas, Rect},
};
use alloc::format;
use sinopia_core::{
    Frame, TextError,
    controls::{
        Change, Command, ReaderScreen,
        type_draft::{
            Bounds,
            Field::{self, *},
            TypeDraft, Value,
        },
    },
    touch::Gesture,
};

const TEXT: &[Field] = &[Face, Size, Weight, Gap, Margin, Alignment];
const LAYOUT: &[Field] = &[Left, Right, Top, Bottom, ParagraphGap, Indent, Hyphens];
const LIMITS: Bounds = Bounds {
    min_size: 16,
    max_size: 96,
    margin: 240,
    gap: 160,
    indent: 160,
};
const PREVIEW: Rect = Rect(845, 22, 299, 82);
const CANCEL: Rect = Rect(56, 1468, 300, 100);
const REVERT: Rect = Rect(398, 1468, 300, 100);
const APPLY: Rect = Rect(740, 1468, 404, 100);
const TABS: [Rect; 2] = [Rect(56, 470, 544, 96), Rect(600, 470, 544, 96)];

struct Row {
    field: Field,
    cy: usize,
    buttons: [Rect; 2],
}

impl Row {
    fn new(field: Field, i: usize, count: usize) -> Self {
        let cy = 578 + (2 * i + 1) * 858 / (2 * count);
        let width = if matches!(field, Face | Weight | Hyphens | Alignment) {
            300
        } else {
            140
        };
        Self {
            field,
            cy,
            buttons: [
                Rect(522, cy - 44, width, 88),
                Rect(1144 - width, cy - 44, width, 88),
            ],
        }
    }

    fn draw(&self, c: &mut Canvas, draft: TypeDraft) {
        c.label(42, self.field.label(), 56..506, self.cy, false);
        let [a, b] = self.buttons;
        let pair = |c: &mut Canvas, off: &str, on: &str, active: bool| {
            c.button(a, off, !active);
            c.button(b, on, active);
        };
        match draft.value(self.field) {
            Value::Choice(off, on, active) => pair(c, off, on, active),
            Value::Font(index) => pair(c, "Serif", "Sans", index == 1),
            value => {
                let label = match value {
                    Value::Inherited(px) => format!("Auto · {px}"),
                    Value::Pixels(px) => format!("{px} px"),
                    _ => unreachable!(),
                };
                c.button(a, "−", false);
                c.label(39, &label, 668..998, self.cy, true);
                c.button(b, "+", false);
            }
        }
    }
}

pub(crate) struct Editor {
    original: TypeDraft,
    draft: TypeDraft,
    layout: bool,
    full: bool,
    error: bool,
}

impl Editor {
    pub fn new(original: TypeDraft) -> Self {
        Self {
            original,
            draft: original,
            layout: false,
            full: false,
            error: false,
        }
    }
    fn rows(&self) -> impl Iterator<Item = Row> + use<> {
        let fields = if self.layout { LAYOUT } else { TEXT };
        fields
            .iter()
            .enumerate()
            .map(move |(i, &field)| Row::new(field, i, fields.len()))
    }

    pub fn input(&mut self, event: Event, screen: &mut ReaderScreen<'_>, frame: &Frame) -> Change {
        if self.full {
            if matches!(
                event,
                Event::Touch(Gesture::Tap(..))
                    | Event::Command(Command::Back | Command::Menu | Command::Select)
            ) {
                self.full = false;
                return Change::Redraw;
            }
            return Change::None;
        }
        match event {
            Event::Command(Command::Back | Command::Menu) => return Change::Closed,
            Event::Command(Command::Select) => {}
            Event::Touch(Gesture::Tap(x, y)) => {
                let hit = |r: Rect| {
                    r.contains(
                        usize::from(x) * 1200 / frame.width(),
                        usize::from(y) * 1600 / frame.height(),
                    )
                };
                if hit(CANCEL) {
                    return Change::Closed;
                }
                if hit(REVERT) {
                    self.draft = self.original;
                    self.error = false;
                    return Change::Redraw;
                }
                if hit(PREVIEW) {
                    self.full = true;
                    return Change::Redraw;
                }
                if let Some(i) = TABS.into_iter().position(hit) {
                    self.layout = i == 1;
                    return Change::Redraw;
                }
                for row in self.rows() {
                    if let Some(i) = row.buttons.into_iter().position(hit)
                        && (row.field != Face || self.draft.settings.font != i)
                        && let Some(catalog) = screen.type_catalog()
                        && self.draft.adjust(row.field, i == 1, catalog, LIMITS)
                    {
                        self.error = false;
                        return Change::Redraw;
                    }
                }
                if !hit(APPLY) {
                    return Change::None;
                }
            }
            _ => return Change::None,
        }
        if self.draft == self.original {
            return Change::Closed;
        }
        let TypeDraft {
            settings,
            layout,
            justified,
        } = self.draft;
        if matches!(screen.apply_layout(settings, layout, justified), Ok(true)) {
            Change::Reflow
        } else {
            self.error = true;
            Change::Redraw
        }
    }

    pub fn draw(&self, screen: &ReaderScreen<'_>, frame: &mut Frame) -> Result<(), TextError> {
        let catalog = screen.type_catalog().ok_or(TextError::InvalidFont)?;
        let mut preview = self.draft;
        if !self.full {
            let margin = preview.settings.style.margin;
            preview.layout.top =
                Some((frame.height() * 130 / 1600) as u16 + preview.layout.top.unwrap_or(margin));
            preview.layout.bottom = Some((frame.height() * 1150 / 1600) as u16);
        }
        frame.clear();
        let ok = preview.preview(frame, catalog, screen.reader().page_text());
        let mut c = Canvas::new(frame, catalog.font_bytes(0).ok_or(TextError::InvalidFont)?)?;
        if self.full {
            if !ok {
                c.label(
                    40,
                    "Preview unavailable · Tap to return",
                    56..1144,
                    800,
                    true,
                );
            }
            return Ok(());
        }
        c.title(64, "Typography", 56..470, 62, false);
        c.label(33, "This book", 480..830, 66, false);
        c.button(PREVIEW, "Full preview", false);
        c.fill(Rect(56, 126, 1088, 3), 0);
        if self.error || !ok {
            c.fill(Rect(0, 130, 1200, 328), 255);
            c.label(
                38,
                if self.error {
                    "Cannot apply this layout. Try smaller values."
                } else {
                    "Open full preview to see this layout."
                },
                56..1144,
                286,
                true,
            );
        }
        c.fill(Rect(56, 464, 1088, 2), 130);
        for (i, r) in TABS.into_iter().enumerate() {
            c.label(42, ["Text", "Layout"][i], r.0..r.0 + r.2, 516, true);
            c.fill(
                Rect(r.0, 562, r.2, if self.layout == (i == 1) { 8 } else { 2 }),
                0,
            );
        }
        for row in self.rows() {
            row.draw(&mut c, self.draft)
        }
        c.fill(Rect(56, 1440, 1088, 3), 0);
        c.button(CANCEL, "Cancel", false);
        c.button(REVERT, "Revert", false);
        c.button(APPLY, "Apply", true);
        Ok(())
    }
}
