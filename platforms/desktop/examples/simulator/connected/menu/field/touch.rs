//! Field-only keyboard. In logical pixels, top = h / 3. The six row centers
//! are top + (2*r + 1)*(h - top)/12. Column centers are (2*c + 1)*w/(2*n)
//! with n = 10 for text and 6 for the bottom controls. Gutters are inert.
use super::Edit;
use sinopia_core::{Frame, PixelFormat, TextReader, TextStyle, View, touch::Gesture};
use std::io;

const LETTERS: [[u8; 10]; 5] = [
    *b"1234567890",
    *b"qwertyuiop",
    *b"asdfghjkl:",
    *b"zxcvbnm./-",
    *b"@_?!#&=+%~",
];

const SYMBOLS: [[u8; 10]; 5] = [
    LETTERS[0],
    *b"!@#$%^&*()",
    *b"[]{}<>=+|\\",
    *b"\"',;:`~./-",
    LETTERS[4],
];

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Layout {
    upper: bool,
    symbols: bool,
}

struct Rect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Layout {
    pub(super) fn shift(&mut self) {
        self.upper = !self.upper;
        self.symbols = false;
    }

    pub(super) fn symbols(&mut self) {
        self.symbols = !self.symbols;
    }

    fn keys(self, frame: &Frame) -> impl Iterator<Item = (Rect, Edit)> + use<> {
        let (w, h) = (frame.width(), frame.height());
        let top = h / 3;
        let gap = w.min(h) / 200;
        let text = if self.symbols { SYMBOLS } else { LETTERS };
        let actions = [
            Edit::Shift,
            Edit::Symbols,
            Edit::Add(' '),
            Edit::Delete,
            Edit::Cancel,
            Edit::Submit,
        ];
        let chars = text.into_iter().flatten().map(move |byte| {
            Edit::Add(char::from(if self.upper {
                byte.to_ascii_uppercase()
            } else {
                byte
            }))
        });
        chars.chain(actions).enumerate().map(move |(i, edit)| {
            let (row, col, n) = if i < 50 {
                (i / 10, i % 10, 10)
            } else {
                (5, i - 50, 6)
            };
            let x = col * w / n + gap;
            let y = top + row * (h - top) / 6 + gap;
            (
                Rect {
                    x,
                    y,
                    w: (col + 1) * w / n - gap - x,
                    h: top + (row + 1) * (h - top) / 6 - gap - y,
                },
                edit,
            )
        })
    }

    pub(super) fn hit(self, frame: &Frame, gesture: Gesture) -> Option<Edit> {
        let Gesture::Tap(x, y) = gesture else {
            return None;
        };
        self.keys(frame).find_map(|(key, edit)| {
            ((key.x..key.x + key.w).contains(&usize::from(x))
                && (key.y..key.y + key.h).contains(&usize::from(y)))
            .then_some(edit)
        })
    }

    // Redraw only on entry or a layout change. Never highlight the last key.
    pub(super) fn draw(self, frame: &mut Frame, blocked: bool) -> io::Result<()> {
        frame.clear();
        let unit = frame.width().min(frame.height()) / 24;
        for (key, edit) in self.keys(frame) {
            let mut buf = [0; 4];
            let (label, active) = match edit {
                Edit::Shift => ("Shift", self.upper),
                Edit::Symbols => (if self.symbols { "ABC" } else { "Sym" }, self.symbols),
                Edit::Add(' ') => ("Space", false),
                Edit::Delete => ("Delete", false),
                Edit::Cancel => ("Cancel", false),
                Edit::Submit => ("Done", !blocked),
                Edit::Add(c) => (&*c.encode_utf8(&mut buf), false),
                _ => unreachable!("only visible keys have labels"),
            };
            let em = if label.len() == 1 {
                unit * 3 / 2
            } else {
                unit.min(key.w / 4)
            };
            key.border(frame, unit / 16, active);
            key.label(frame, label, em, active)?;
        }
        Ok(())
    }
}

pub(super) fn header(
    frame: &mut Frame,
    title: &str,
    preview: &str,
    toolbar: &str,
    warning: Option<&str>,
) -> io::Result<()> {
    let top = frame.height() / 3;
    let unit = frame.width().min(frame.height()) / 24;
    for row in frame.rows_mut().take(top) {
        row.fill(255);
    }
    let band = |y, h| Rect {
        x: unit,
        y,
        w: frame.width() - 2 * unit,
        h,
    };
    let heading = band(0, top / 3);
    let field = band(top / 3, top / 3);
    let hint = band(2 * top / 3, top / 3);
    heading.label(frame, title, 3 * unit / 2, false)?;
    field.border(frame, unit / 12, false);
    field.label(frame, preview, 5 * unit / 4, false)?;
    let help = format!("Tap keys or type · {toolbar} for groups");
    hint.label(frame, warning.unwrap_or(&help), unit, false)
}

impl Rect {
    fn border(&self, frame: &mut Frame, stroke: usize, fill: bool) {
        for dy in 0..self.h {
            let y = self.y + dy;
            let width = if fill || dy < stroke || dy >= self.h - stroke {
                self.w
            } else {
                stroke
            };
            for x in self.x..self.x + width {
                frame.set_gray(x, y, 0);
            }
            if width < self.w {
                for x in self.x + self.w - width..self.x + self.w {
                    frame.set_gray(x, y, 0);
                }
            }
        }
    }

    // One bounded text strip at a time, keeping a common baseline for
    // punctuation. For a long field, drop leading characters until the
    // cursor fits. The caller supplies only a masked preview for passwords.
    fn label(&self, frame: &mut Frame, mut text: &str, em: usize, inverse: bool) -> io::Result<()> {
        let w = self.w - 2 * (em / 6);
        let h = (em * 6).div_ceil(5);
        let mut strip = Frame::new(w as u16, h as u16, w * h).map_err(io::Error::other)?;
        let style = TextStyle {
            font_size: em as u16,
            margin: 0,
            line_gap: 0,
        };
        let mut line = text.to_owned();
        loop {
            let len = line.len();
            let reader = TextReader::new(line, sinopia_fonts::SANS, &strip, style)
                .map_err(io::Error::other)?;
            if reader.page_text().len() == len || text.is_empty() {
                reader.render(&mut strip);
                break;
            }
            text = &text[text.chars().next().unwrap().len_utf8()..];
            line = format!("…{text}");
        }
        let width = strip
            .pixels()
            .chunks_exact(w)
            .filter_map(|row| row.iter().rposition(|&gray| gray < 255))
            .max()
            .map_or(0, |x| x + 1);
        let left = self.x + (self.w - width) / 2;
        let top = self.y + (self.h - h) / 2;
        for y in 0..h {
            for x in 0..width {
                let mut gray = strip.gray_at(x, y);
                if frame.format() == PixelFormat::Mono1 {
                    gray = if gray <= 153 { 0 } else { 255 };
                }
                frame.set_gray(left + x, top + y, if inverse { 255 - gray } else { gray });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_profile_shows_labeled_targets_for_all_printable_ascii() {
        for (w, h, format) in [
            (480, 800, PixelFormat::Mono1),
            (800, 480, PixelFormat::Mono1),
            (1236, 1648, PixelFormat::Gray8),
            (1264, 1680, PixelFormat::Gray8),
        ] {
            let mut frame = Frame::with_format(w, h, format, 1264 * 1680).unwrap();
            let mut chars = Vec::new();
            let mut layout = Layout::default();
            for layer in 0..3 {
                match layer {
                    1 => layout.shift(),
                    2 => layout.symbols(),
                    _ => {}
                }
                layout.draw(&mut frame, false).unwrap();
                for (i, (key, _)) in layout.keys(&frame).enumerate() {
                    // Both ink and paper inside each outline, even for "."
                    // and the inverted controls on monochrome panels.
                    for dark in [true, false] {
                        assert!(
                            (key.y + 4..key.y + key.h - 4).any(|y| {
                                (key.x + 4..key.x + key.w - 4)
                                    .any(|x| (frame.gray_at(x, y) < 128) == dark)
                            }),
                            "empty key {i} on {w}x{h}, layer {layer}"
                        );
                    }
                    let x = (key.x + key.w / 2) as u16;
                    let y = (key.y + key.h / 2) as u16;
                    if let Some(Edit::Add(c)) = layout.hit(&frame, Gesture::Tap(x, y)) {
                        chars.push(c);
                    }
                    assert!(
                        layout
                            .hit(&frame, Gesture::Tap(key.x as u16 - 1, y))
                            .is_none()
                    );
                }
            }
            chars.sort_unstable();
            chars.dedup();
            assert!(chars.into_iter().eq(' '..='~'));
        }
    }
}
