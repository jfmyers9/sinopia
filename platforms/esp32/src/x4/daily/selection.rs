//! One release, one presentation. The retained reading frame supplies the
//! footer, links and saved underlines. Never allocate a per-word hit map.
use super::{
    App, Button, Display, Event, Frame, Gesture, Host, Reader, Result, State, View,
    device::list::{fill, invert},
    io,
};
use alloc::boxed::Box;
use sinopia_core::{TextReader, controls::bookshelf::Labels, selection::Selection};

type Point = (u16, u16);
const WIDTH: usize = 400;
const HEIGHT: usize = 64;

#[derive(Clone, Copy, Default)]
struct Handle {
    x: usize,
    top: usize,
    bottom: usize,
}

#[derive(Clone)]
pub(super) struct Panel {
    words: Selection,
    start: bool,
    left: Handle,
    right: Handle,
    bar: (usize, usize),
    covered: core::ops::Range<usize>,
}

enum Action {
    Ignore,
    Draw,
    Define,
    Save,
    Cancel,
}

impl Panel {
    pub(super) fn new(words: Selection) -> Self {
        Self {
            words,
            start: false,
            left: Handle::default(),
            right: Handle::default(),
            bar: (0, 0),
            covered: 0..0,
        }
    }

    fn handle(&self, (x, y): Point) -> Option<bool> {
        let distance =
            |a: usize, b: usize| a.abs_diff(x.into()).pow(2) + b.abs_diff(y.into()).pow(2);
        let left = distance(self.left.x, self.left.top);
        let right = distance(self.right.x, self.right.bottom);
        (left.min(right) <= 31 * 31).then_some(left < right)
    }

    fn over_bar(&self, x: u16, y: u16) -> bool {
        let (l, t) = self.bar;
        (l..l + WIDTH).contains(&usize::from(x)) && (t..t + HEIGHT).contains(&usize::from(y))
    }

    fn input(&mut self, reader: &TextReader<'_>, event: Event) -> Action {
        use Action::*;
        let page = reader.page_text();
        let redraw = |changed| if changed { Draw } else { Ignore };
        match event {
            Event::Button(Button::HoldMiddle) => Cancel,
            Event::Button(Button::Middle) => Save,
            Event::Button(Button::Page(k)) => redraw(self.words.adjust(page, self.start, k)),
            Event::Touch(Gesture::Hold(x, y)) => {
                if self.covered.contains(&usize::from(y)) {
                    return Ignore;
                }
                let Some(byte) = reader.page_byte_at(x, y) else {
                    return Ignore;
                };
                let Some(words) = Selection::between(page, byte, byte) else {
                    return Ignore;
                };
                *self = Self::new(words);
                Draw
            }
            Event::Touch(Gesture::Tap(x, y)) => {
                if self.over_bar(x, y) {
                    return match usize::from(x) - self.bar.0 {
                        0..120 => Define,
                        120..280 => Save,
                        _ => Cancel,
                    };
                }
                if let Some(start) = self.handle((x, y)) {
                    let changed = self.start != start;
                    self.start = start;
                    return redraw(changed);
                }
                if self.covered.contains(&usize::from(y)) {
                    return Ignore;
                }
                let Some(byte) = reader.page_byte_at(x, y) else {
                    return Ignore;
                };
                let range = self.words.range();
                let start = byte.abs_diff(range.start) < byte.abs_diff(range.end);
                let changed = self.words.move_edge(page, start, byte);
                if changed {
                    self.start = start;
                }
                redraw(changed)
            }
            Event::Drag(from, (x, y)) => {
                if self.over_bar(from.0, from.1) {
                    return Ignore;
                }
                let Some(start) = self.handle(from) else {
                    return Ignore;
                };
                let handle = if start { self.left } else { self.right };
                // Release over a word, or slide along the line by its knob.
                let mid = (handle.top + handle.bottom) / 2;
                let hit_y = if y.abs_diff(from.1) < 12 {
                    mid as u16
                } else {
                    y
                };
                let Some(byte) = reader
                    .page_byte_at(x, hit_y)
                    .or_else(|| reader.page_byte_at(x, hit_y.saturating_sub(6)))
                    .or_else(|| reader.page_byte_at(x, hit_y.saturating_add(6)))
                else {
                    return Ignore;
                };
                let changed = self.words.move_edge(page, start, byte);
                let switched = start != self.start;
                self.start = start;
                redraw(changed || switched)
            }
            _ => Ignore,
        }
    }

    pub(super) fn draw(&mut self, frame: &mut Frame, app: &App<'_>) -> Result<()> {
        super::copy_page(frame, app);
        let mut first = true;
        app.session()
            .reader()
            .highlight_rects(self.words.range(), |xs, ys| {
                let xs = xs.start..xs.end.min(480);
                let ys = ys.start..ys.end.min(800);
                if xs.is_empty() || ys.is_empty() {
                    return;
                }
                if first {
                    self.left = Handle {
                        x: xs.start.saturating_sub(2).clamp(2, 477),
                        top: ys.start,
                        bottom: ys.end,
                    };
                    first = false;
                }
                self.right = Handle {
                    x: (xs.end + 2).min(477),
                    top: ys.start,
                    bottom: ys.end,
                };
                for y in ys {
                    for x in xs.clone() {
                        if (x + 2 * y) % 4 == 0 {
                            frame.set_gray(x, y, 0);
                        }
                    }
                }
            });
        if first {
            return Err("Selection outside visible text".into());
        }
        self.draw_toolbar(frame, app.frame())?;
        for (h, start) in [(self.left, true), (self.right, false)] {
            let cy = if start { h.top } else { h.bottom };
            fill(frame, h.x - 1, h.top, 3, h.bottom - h.top);
            for y in cy.saturating_sub(12)..=(cy + 12).min(799) {
                for x in h.x.saturating_sub(12)..=(h.x + 12).min(479) {
                    let d = x.abs_diff(h.x).pow(2) + y.abs_diff(cy).pow(2);
                    if d <= 144 {
                        let black = d <= 100 && (start == self.start || d >= 36);
                        frame.set_gray(x, y, if black { 0 } else { 255 });
                    }
                }
            }
        }
        Ok(())
    }

    fn draw_toolbar(&mut self, frame: &mut Frame, page: &Frame) -> Result<()> {
        let mid = if self.left.top == self.right.top {
            (self.left.x + self.right.x) / 2
        } else {
            240
        };
        let l = mid.saturating_sub(WIDTH / 2).clamp(12, 468 - WIDTH);
        let above = self.left.top >= HEIGHT + 36;
        let t = if above {
            self.left.top - HEIGHT - 28
        } else if self.right.bottom + HEIGHT + 36 <= 800 {
            self.right.bottom + 28
        } else {
            // A page-spanning selection still needs both handles exposed.
            368
        };
        self.bar = (l, t);
        // Clear to the nearest gap between lines. Otherwise the pointer
        // can merge with a glyph and leave half-words around the toolbar.
        let blank = |&y: &usize| {
            page.pixels()[y * page.stride()..(y + 1) * page.stride()]
                .iter()
                .all(|&b| b == 255)
        };
        let top = t - if t > self.right.bottom { 16 } else { 5 };
        let bottom = t + HEIGHT + if above { 16 } else { 5 };
        let top = (top.saturating_sub(28)..=top)
            .rev()
            .find(blank)
            .unwrap_or(top);
        let bottom = (bottom..=(bottom + 28).min(799))
            .find(blank)
            .unwrap_or(bottom);
        let top = if t > self.right.bottom {
            top.max(self.right.bottom)
        } else {
            top
        };
        let bottom = if above {
            bottom.min(self.left.top)
        } else {
            bottom
        };
        self.covered = top..bottom;
        for row in frame.rows_mut().skip(top).take(bottom - top) {
            row.fill(255);
        }
        let font = Labels::new(sinopia_fonts::SANS)?;
        for (text, a, b) in [
            ("Define", 0, 120),
            ("Highlight", 120, 280),
            ("Cancel", 280, 400),
        ] {
            font.line(frame, 26., text, l + a..l + b, t + HEIGHT / 2, true);
        }
        for i in 0..HEIGHT {
            let inset = [8, 6, 4, 3, 2, 2, 1, 1]
                .get(i.min(HEIGHT - 1 - i))
                .copied()
                .unwrap_or(0);
            invert(frame, l + inset, l + WIDTH - inset, t + i, 1);
        }
        for x in [l + 120, l + 280] {
            invert(frame, x, x + 1, t + 10, HEIGHT - 20);
        }
        if above || t > self.right.bottom {
            let pointer = mid.clamp(l + 22, l + WIDTH - 22);
            for i in 0..12 {
                let y = if above { t + HEIGHT + i } else { t - 1 - i };
                fill(frame, pointer - 12 + i, y, 24 - 2 * i, 1);
            }
        }
        Ok(())
    }
}

impl Reader<'_> {
    pub fn selecting(&self) -> bool {
        matches!(
            self.overlay.as_ref().map(|o| &o.view),
            Some(View::Selection(_))
        )
    }

    pub(super) fn select_at(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        x: u16,
        y: u16,
    ) -> Result<bool> {
        let reader = self.app.session().reader();
        let Some(words) = reader
            .page_byte_at(x, y)
            .and_then(|at| Selection::between(reader.page_text(), at, at))
        else {
            return Ok(false);
        };
        self.show_selection(panel, host, words)
    }

    pub(super) fn show_selection(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        words: Selection,
    ) -> Result<bool> {
        self.show_on_page(panel, host, |frame, app| {
            let mut next = Box::new(Panel::new(words));
            next.draw(frame, app)?;
            Ok(View::Selection(next))
        })
    }

    pub(super) fn selection_input(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        event: Event,
    ) -> Result<bool> {
        let Some(overlay) = &mut self.overlay else {
            return Ok(false);
        };
        let View::Selection(current) = &mut overlay.view else {
            return Ok(false);
        };
        let mut next = (**current).clone();
        match next.input(self.app.session().reader(), event) {
            Action::Ignore => {}
            Action::Draw => {
                // Do not arm a moved toolbar until its refresh succeeds.
                next.draw(&mut overlay.frame, &self.app)?;
                panel.present(&overlay.frame)?;
                **current = next;
            }
            Action::Cancel => return self.close(panel, host),
            Action::Save => return self.save_selection(panel, host, next.words),
            Action::Define => {
                self.overlay = None;
                self.app.state = State::Failed;
                self.app
                    .session
                    .define_selection(&mut self.app.frame, panel, &next.words)?;
                self.app.state = State::Awake;
            }
        }
        Ok(false)
    }
}
