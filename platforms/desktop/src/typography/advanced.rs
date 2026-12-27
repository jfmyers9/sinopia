//! A draft stays local to this overlay until Apply. Settings in this view
//! are in logical pixels, even when the reader is on a Retina display.
use super::{Layout, Typography};
use crate::DEFAULT_FONT;
use sinopia_core::{
    Frame,
    controls::{Change, Command, ReaderScreen, labels, move_focus},
    touch::Gesture,
};

const RESET: usize = 10;
const APPLY: usize = 11;
const CANCEL: usize = 12;
const ROWS: usize = CANCEL + 1;

#[derive(Clone, Copy, PartialEq)]
enum Scope {
    Defaults,
    Book,
    Inherit,
}

pub struct Advanced<'a> {
    typography: &'a Typography,
    scope: Scope,
    draft: Layout,
    book_override: bool,
    focus: usize,
    scale: u16,
    margin: u16,
    error: Option<&'static str>,
}

impl<'a> Advanced<'a> {
    pub fn open(typography: &'a Typography, screen: &ReaderScreen<'a>) -> Self {
        let id = screen.reader().book_id();
        let book_override = typography.overrides.borrow().contains_key(&id);
        Self {
            typography,
            scope: if book_override {
                Scope::Book
            } else {
                Scope::Defaults
            },
            draft: typography.advanced_for(id),
            book_override,
            focus: 0,
            scale: screen.scale_percent(),
            margin: screen.settings().style.margin,
            error: None,
        }
    }

    fn inherit(&mut self) {
        self.scope = if self.book_override {
            Scope::Inherit
        } else {
            Scope::Defaults
        };
        self.draft = self.typography.defaults.get();
    }

    fn adjust(&mut self, right: bool) {
        if self.focus == 0 {
            if self.scope == Scope::Book {
                self.inherit();
            } else {
                self.scope = Scope::Book;
            }
            return;
        }
        // Never convert an existing book override into new global defaults
        // merely by changing a field after selecting Use defaults.
        if self.scope == Scope::Inherit {
            self.scope = Scope::Book;
        }
        let step = |value: u16| {
            if right {
                value.saturating_add(1)
            } else {
                value.saturating_sub(1)
            }
        };
        let side = |value: &mut Option<u16>| {
            let new = step(value.unwrap_or(self.margin));
            *value = (new != self.margin).then_some(new);
        };
        let v = &mut self.draft.values;
        match self.focus {
            1 => side(&mut v.left),
            2 => side(&mut v.right),
            3 => side(&mut v.top),
            4 => side(&mut v.bottom),
            5 => v.paragraph_gap = step(v.paragraph_gap),
            6 => v.indent = step(v.indent),
            7 => v.bold = !v.bold,
            8 => self.draft.justified = !self.draft.justified,
            9 => v.hyphenate = !v.hyphenate,
            _ => {}
        }
    }

    fn apply(&mut self, screen: &mut ReaderScreen<'a>) -> Change {
        let id = screen.reader().book_id();
        let previous = screen.settings();
        let layout = screen.reader().layout_options();
        let justified = screen.reader().justified();
        let settings = if self.scope == Scope::Inherit {
            self.typography.global.get()
        } else {
            previous
        };
        let scaled = self.draft.scaled(screen.scale_percent());
        if !matches!(
            screen.apply_layout(settings, scaled, self.draft.justified),
            Ok(true)
        ) {
            self.error = Some("Cannot fit this layout. Reduce margins or indent.");
            return Change::Redraw;
        }
        let result = match self.scope {
            Scope::Book => self.typography.save_book(id, self.draft, settings),
            Scope::Inherit => self.typography.clear_book(id),
            Scope::Defaults => {
                let saved = self
                    .typography
                    .directory
                    .as_ref()
                    .map_or(Ok(()), |dir| self.draft.save(dir, None));
                if saved.is_ok() {
                    self.typography.defaults.set(self.draft);
                }
                saved
            }
        };
        if let Err(error) = result {
            eprintln!("sinopia: cannot save layout: {error}");
            if !matches!(screen.apply_layout(previous, layout, justified), Ok(true)) {
                eprintln!("sinopia: cannot reload previous page after write failure");
                return Change::Reflow;
            }
            self.error = Some("Could not save. Retry or cancel.");
            return Change::Redraw;
        }
        if previous == settings && layout == scaled && justified == self.draft.justified {
            Change::Closed
        } else {
            Change::Reflow
        }
    }

    pub fn command(
        &mut self,
        command: Command,
        screen: &mut ReaderScreen<'a>,
        _: &Frame,
    ) -> Change {
        self.scale = screen.scale_percent();
        if matches!(command, Command::Turn(_)) {
            return Change::None;
        }
        self.error = None;
        match command {
            Command::Up | Command::Down => self.focus = move_focus(self.focus, ROWS, command),
            Command::Left | Command::Right if self.focus < RESET => {
                self.adjust(command == Command::Right)
            }
            Command::Back | Command::Menu => return Change::Closed,
            Command::Select if self.focus == CANCEL => return Change::Closed,
            Command::Select if self.focus == RESET => {
                if self.scope == Scope::Defaults {
                    self.draft = Layout::default();
                } else {
                    self.inherit();
                }
                self.focus = APPLY;
            }
            Command::Select => return self.apply(screen),
            _ => return Change::None,
        }
        Change::Redraw
    }

    pub fn touch(
        &mut self,
        gesture: Gesture,
        screen: &mut ReaderScreen<'a>,
        frame: &Frame,
    ) -> Change {
        let Gesture::Tap(x, y) = gesture else {
            return Change::None;
        };
        let (x, y) = (usize::from(x), usize::from(y));
        let g = Geometry::new(frame, self.scale);
        let Some(index) = y.checked_sub(g.first).map(|n| n / g.row) else {
            return Change::None;
        };
        if index >= ROWS || !(g.left..g.right).contains(&x) {
            return Change::None;
        }
        self.focus = index;
        let action = if index >= RESET {
            Command::Select
        } else if x < g.split {
            Command::Left
        } else {
            Command::Right
        };
        self.command(action, screen, frame)
    }

    fn rows(&self) -> [(&'static str, String); ROWS] {
        let v = self.draft.values;
        let side = |value: Option<u16>| {
            value.map_or_else(|| format!("Auto · {}", self.margin), |v| v.to_string())
        };
        let scope = match self.scope {
            Scope::Defaults => "Defaults",
            Scope::Book => "This book",
            Scope::Inherit => "Use defaults",
        };
        [
            ("Save for", scope.to_owned()),
            ("Left margin", side(v.left)),
            ("Right margin", side(v.right)),
            ("Top margin", side(v.top)),
            ("Bottom margin", side(v.bottom)),
            ("Paragraph gap", v.paragraph_gap.to_string()),
            ("First-line indent", v.indent.to_string()),
            ("Weight", if v.bold { "Bold" } else { "Regular" }.to_owned()),
            (
                "Alignment",
                if self.draft.justified {
                    "Justified"
                } else {
                    "Left"
                }
                .to_owned(),
            ),
            (
                "Hyphenation",
                if v.hyphenate { "Auto" } else { "Off" }.to_owned(),
            ),
            (
                if self.scope == Scope::Defaults {
                    "Reset advanced layout"
                } else {
                    "Use reading defaults"
                },
                String::new(),
            ),
            ("Apply", String::new()),
            ("Cancel", String::new()),
        ]
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn accessible(&self) -> crate::window::accessibility::Page {
        let mut page =
            crate::window::accessibility::Page::overlay("advanced", "Advanced typography");
        let rows = self.rows();
        let (name, value) = &rows[self.focus];
        page.text(self.error.unwrap_or_default());
        page.adjustments(format!("{name} {value}"), self.focus < RESET);
        page
    }

    pub fn draw(&self, frame: &mut Frame) {
        let g = Geometry::new(frame, self.scale);
        if g.row < 6 {
            return;
        }
        let title = g.first - 2 * g.row;
        let bottom = g.first + (ROWS + 1) * g.row;
        for y in title..bottom {
            for x in g.left..g.right {
                let border = x == g.left || x + 1 == g.right || y == title || y + 1 == bottom;
                frame.set_gray(x, y, if border { 0 } else { 255 });
            }
        }
        let body = g.row * 3 / 5;
        let inset = g.row / 2;
        let left = g.left + inset;
        let right = g.right - inset;
        let draw = |f: &mut Frame, text: &str, x, y, size, end| {
            labels::draw(f, DEFAULT_FONT, text, x, y, size, end)
        };
        draw(
            frame,
            "Advanced typography",
            left,
            title + g.row / 4,
            g.row * 3 / 4,
            right,
        );
        let help = self.error.unwrap_or(match self.scope {
            Scope::Defaults => "Applies to books without an override.",
            Scope::Book => "Includes this book’s Aa settings.",
            Scope::Inherit => "Apply to remove this book’s override.",
        });
        draw(frame, help, left, title + g.row * 6 / 5, g.row / 2, right);
        let rows = self.rows();
        let minus = g.split - 5 * g.row / 2;
        for (index, (label, value)) in rows.iter().enumerate() {
            let y = g.first + index * g.row;
            let top = y + (g.row - body) / 2;
            draw(
                frame,
                label,
                left,
                top,
                body,
                if index < RESET { minus } else { right },
            );
            if index < RESET {
                let plus = right - g.row / 2;
                draw(frame, "−", minus, top, body, minus + g.row / 2);
                draw(frame, value, minus + g.row * 3 / 4, top, body, plus);
                draw(frame, "+", plus, top, body, right);
            }
            if index == self.focus {
                for yy in y..y + g.row {
                    for xx in g.left + inset / 2..g.right - inset / 2 {
                        frame.set_gray(xx, yy, 255 - frame.gray_at(xx, yy));
                    }
                }
            }
        }
        draw(
            frame,
            "← / → adjust    Enter apply    Esc cancel",
            left,
            bottom - g.row * 3 / 4,
            g.row / 2,
            right,
        );
    }
}

struct Geometry {
    left: usize,
    right: usize,
    first: usize,
    split: usize,
    row: usize,
}

impl Geometry {
    fn new(frame: &Frame, scale: u16) -> Self {
        let row = (usize::from(scale) * 32 / 100)
            .min(frame.width() / 14)
            .min(frame.height() / (ROWS + 4))
            .max(1);
        let width = 13 * row;
        let left = frame.width().saturating_sub(width) / 2;
        let right = left + width;
        let first = frame.height().saturating_sub((ROWS + 3) * row) / 2 + 2 * row;
        Self {
            left,
            right,
            first,
            row,
            split: right - 7 * row / 2,
        }
    }
}
