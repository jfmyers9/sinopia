use super::{Illustration, Layout};
use ab_glyph::{Font, FontRef, ScaleFont};
use sinopia_core::{Frame, controls::labels::draw};
use sinopia_fonts::{SANS, SERIF};

#[derive(Clone, Copy)]
pub(super) enum Button {
    Done,
    Minus,
    Plus,
    Fit,
}

#[derive(Clone, Copy)]
struct Rect(usize, usize, usize, usize);

fn width(font: &[u8], text: &str, size: usize) -> usize {
    let Ok(font) = FontRef::try_from_slice(font) else {
        return 0;
    };
    let face = font.as_scaled(size as f32);
    text.chars()
        .map(|c| face.h_advance(face.glyph_id(c)))
        .sum::<f32>()
        .ceil() as usize
}

impl Rect {
    fn fill(self, frame: &mut Frame, gray: u8, radius: usize) {
        let Self(x, y, w, h) = self;
        for line in 0..h {
            let dy = radius.saturating_sub(line.min(h - line - 1));
            let inset = radius - (radius * radius - dy * dy).isqrt();
            for col in inset..w.saturating_sub(inset) {
                frame.set_gray(x + col, y + line, gray);
            }
        }
    }

    fn text(self, frame: &mut Frame, text: &str, size: usize) {
        let Self(x, y, w, h) = self;
        let left = x + w.saturating_sub(width(SANS, text, size)) / 2;
        draw(
            frame,
            SANS,
            text,
            left,
            y + h.saturating_sub(size) / 2,
            size,
            x + w,
        );
    }
}

impl Layout {
    fn buttons(&self, frame: &Frame) -> [(Button, Rect); 4] {
        let u = self.unit;
        let (w, h) = (frame.width(), frame.height());
        let (mid, bottom) = (w / 2, h - 7 * u / 2);
        [
            (Button::Done, Rect(w - 5 * u, u, 4 * u, 2 * u)),
            (Button::Minus, Rect(mid - 7 * u, bottom, 3 * u, 2 * u)),
            (Button::Plus, Rect(mid, bottom, 3 * u, 2 * u)),
            (Button::Fit, Rect(mid + 4 * u, bottom, 3 * u, 2 * u)),
        ]
    }

    pub(super) fn control_at(&self, frame: &Frame, x: usize, y: usize) -> Option<Button> {
        self.buttons(frame)
            .into_iter()
            .find_map(|(action, Rect(l, t, w, h))| {
                ((l..l + w).contains(&x) && (t..t + h).contains(&y)).then_some(action)
            })
    }
}

impl Illustration {
    pub(super) fn controls(&self, frame: &mut Frame, layout: &Layout) {
        let (w, h, u) = (frame.width(), frame.height(), layout.unit);
        if u == 0 {
            return;
        }
        let title = self.caption.trim();
        let title = if title.is_empty() {
            "Illustration"
        } else {
            title
        };
        let edge = w - 6 * u;
        let max_size = 7 * u / 4;
        let available = edge - u;
        let span = width(SERIF, title, max_size).max(1);
        let size = (max_size * available / span).clamp(5 * u / 4, max_size);
        let top = (u + max_size - size) / 2;
        if width(SERIF, title, size) <= available {
            draw(frame, SERIF, title, u, top, size, edge);
        } else {
            let stop = edge - size;
            let consumed = draw(frame, SERIF, title, u, top, size, stop);
            let end = (u + width(SERIF, title[..consumed].trim_end(), size)).min(stop);
            draw(frame, SERIF, "…", end, top, size, edge);
        }
        draw(
            frame,
            SANS,
            &format!("{} × {} px", self.image.width(), self.image.height()),
            u,
            9 * u / 4,
            u,
            edge,
        );
        Rect(0, 4 * u, w, h - 8 * u).fill(frame, 242, 0);
        for (button, area) in layout.buttons(frame) {
            let (label, size) = match button {
                Button::Done => ("Done", u),
                Button::Minus => ("−", 3 * u / 2),
                Button::Plus => ("+", 3 * u / 2),
                Button::Fit => ("Fit", u),
            };
            area.fill(frame, 230, u / 3);
            area.text(frame, label, size);
        }
        Rect(w / 2 - 4 * u, h - 7 * u / 2, 4 * u, 2 * u).text(frame, &format!("{}×", self.zoom), u);
        let hint = if self.zoom == 1 {
            "Tap to enlarge"
        } else {
            "Swipe or use arrow keys to pan"
        };
        Rect(0, h - 3 * u / 2, w, 5 * u / 4).text(frame, hint, u);
    }
}
