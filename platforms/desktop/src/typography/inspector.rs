//! Wide windows show the passage beside the controls, portrait windows above.
//! Compact windows retain the modal controls and their original hit geometry.
use super::{TypeCatalog, Typography, scale_style};
use sinopia_core::{
    Frame,
    controls::{
        ReaderScreen,
        bookshelf::Labels,
        type_draft::{Field, TypeDraft, Value},
    },
    touch::Gesture,
};

const WIDTH: usize = 404;
const FIRST: usize = 104;

pub(crate) struct Inspector {
    left: usize,
    top: usize,
    scale: usize,
    advanced: bool,
}

impl Inspector {
    pub fn new(frame: &Frame, screen: &ReaderScreen<'_>, advanced: bool) -> Option<Self> {
        let scale = usize::from(screen.scale_percent());
        if scale == 0 || screen.type_catalog().is_none() {
            return None;
        }
        let (w, h) = (frame.width() * 100 / scale, frame.height() * 100 / scale);
        let width = WIDTH * scale / 100;
        let (left, top) = if w >= 760 && h >= 600 {
            (frame.width() - width, 0)
        } else if w >= 560 && h >= 790 {
            (
                (frame.width() - width) / 2,
                frame.height() - (if advanced { 600 } else { 540 }) * scale / 100,
            )
        } else {
            return None;
        };
        Some(Self {
            left,
            top,
            scale,
            advanced,
        })
    }

    fn row(&self) -> usize {
        if self.advanced { 34 } else { 68 }
    }
    fn count(&self) -> usize {
        if self.advanced { 10 } else { 4 }
    }
    fn footer(&self) -> usize {
        FIRST + self.row() * self.count() + if self.advanced { 58 } else { 28 }
    }

    pub fn hit(&self, gesture: Gesture) -> Option<(usize, bool)> {
        let Gesture::Tap(x, y) = gesture else {
            return None;
        };
        let x = usize::from(x).checked_sub(self.left)? * 100 / self.scale;
        let y = usize::from(y).checked_sub(self.top)? * 100 / self.scale;
        if !(20..384).contains(&x) {
            return None;
        }
        let index = y.checked_sub(FIRST)? / self.row();
        if index < self.count() {
            return Some((index, x >= 266));
        }
        if self.advanced && (454..490).contains(&y) {
            return Some((10, false));
        }
        if (self.footer()..self.footer() + 44).contains(&y) {
            let apply = if self.advanced { 11 } else { 4 };
            if x >= 210 {
                return Some((apply, true));
            }
            if x < 194 {
                return Some((apply + 1, false));
            }
        }
        None
    }

    pub fn basic(&self, frame: &mut Frame, screen: &ReaderScreen<'_>, types: &Typography) {
        let Some((settings, focus)) = screen.menu_draft() else {
            return;
        };
        let draft = TypeDraft {
            settings,
            ..screen.type_draft()
        };
        let rows = Field::BASIC.map(|field| {
            let value = match draft.value(field) {
                Value::Font(index) => types.font_name(index).to_owned(),
                Value::Pixels(px) => format!("{px} px"),
                _ => unreachable!(),
            };
            (field.label(), value)
        });
        let book = types.books.options.per_book
            || types
                .overrides
                .borrow()
                .contains_key(&screen.reader().book_id());
        let caption = if screen.menu_error().is_some() {
            "Check the font, margins and size."
        } else if book {
            "This book"
        } else {
            "Reading defaults"
        };
        self.draw(
            frame,
            screen,
            Panel {
                draft,
                focus,
                rows: &rows,
                caption,
            },
        )
    }

    pub(super) fn draw(&self, frame: &mut Frame, screen: &ReaderScreen<'_>, panel: Panel<'_>) {
        let Panel {
            mut draft,
            focus,
            rows,
            caption,
        } = panel;
        let catalog = screen.type_catalog().expect("inspector requires a catalog");
        draft.settings.style = scale_style(draft.settings.style, screen.scale_percent());
        let horizontal = self.top == 0;
        let (edge, extent, preview_width, preview_height) = if horizontal {
            (
                &mut draft.layout.right,
                frame.width() - self.left,
                self.left,
                frame.height(),
            )
        } else {
            (
                &mut draft.layout.bottom,
                frame.height() - self.top,
                frame.width(),
                self.top,
            )
        };
        *edge = Some(
            edge.unwrap_or(draft.settings.style.margin)
                .saturating_add(extent as u16),
        );
        frame.clear();
        let ok = draft.preview(frame, catalog, screen.reader().page_text());
        let px = |n: usize| n * self.scale / 100;
        let py = |y| self.top + px(y);
        let sans = Labels::new(sinopia_fonts::SANS).expect("built-in sans");
        let serif = Labels::new(crate::DEFAULT_FONT).expect("built-in serif");
        let line = |frame: &mut Frame,
                    size: usize,
                    text: &str,
                    x: std::ops::Range<usize>,
                    y: usize,
                    center| {
            sans.line(
                frame,
                px(size) as f32,
                text,
                self.left + px(x.start)..self.left + px(x.end),
                py(y),
                center,
            );
        };
        let fill =
            |frame: &mut Frame, x: std::ops::Range<usize>, y: std::ops::Range<usize>, gray| {
                for j in py(y.start)..py(y.end) {
                    for i in self.left + px(x.start)..self.left + px(x.end) {
                        frame.set_gray(i, j, gray)
                    }
                }
            };
        if !ok {
            sans.line(
                frame,
                px(18) as f32,
                "Preview does not fit",
                0..preview_width,
                preview_height / 2,
                true,
            );
        }
        if horizontal {
            for y in 0..frame.height() {
                frame.set_gray(self.left, y, 100)
            }
        } else {
            for x in 0..frame.width() {
                frame.set_gray(x, self.top, 100)
            }
        }
        serif.line(
            frame,
            px(34) as f32,
            if self.advanced {
                "Advanced layout"
            } else {
                "Typography"
            },
            self.left + px(24)..frame.width(),
            py(37),
            false,
        );
        line(frame, 18, caption, 24..384, 74, false);
        fill(frame, 20..384, 95..96, 80);
        for (i, (label, value)) in rows.iter().take(self.count()).enumerate() {
            let top = FIRST + i * self.row();
            let cy = top + self.row() / 2;
            if focus == i {
                fill(frame, 20..384, top..top + self.row(), 231);
                fill(frame, 20..24, top..top + self.row(), 0);
            }
            line(frame, 18, label, 32..162, cy, false);
            line(frame, 24, "−", 162..194, cy, true);
            line(frame, 18, value, 194..342, cy, true);
            line(frame, 24, "+", 342..380, cy, true);
            fill(frame, 20..384, top + self.row() - 1..top + self.row(), 190);
        }
        if self.advanced {
            fill(
                frame,
                20..384,
                454..490,
                if focus == 10 { 205 } else { 240 },
            );
            line(frame, 18, rows[10].0, 24..380, 472, true);
        }
        let y = self.footer();
        let apply = if self.advanced { 11 } else { 4 };
        for (i, label, x) in [(apply, "Apply", 210), (apply + 1, "Cancel", 20)] {
            fill(frame, x..x + 174, y..y + 44, 0);
            fill(
                frame,
                x + 1..x + 173,
                y + 1..y + 43,
                if focus == i { 210 } else { 255 },
            );
            line(frame, 19, label, x..x + 174, y + 22, true);
            if i == apply {
                for j in py(y)..py(y + 44) {
                    for k in self.left + px(x)..self.left + px(x + 174) {
                        frame.set_gray(k, j, 255 - frame.gray_at(k, j))
                    }
                }
            }
        }
        line(
            frame,
            16,
            "← → Adjust     Enter Apply     Esc Cancel",
            20..384,
            y + 74,
            true,
        );
        if !self.advanced {
            line(
                frame,
                16,
                "Press L while reading for advanced layout.",
                20..384,
                y + 106,
                true,
            );
        }
    }
}

pub(super) struct Panel<'a> {
    pub draft: TypeDraft,
    pub focus: usize,
    pub rows: &'a [(&'a str, String)],
    pub caption: &'a str,
}
