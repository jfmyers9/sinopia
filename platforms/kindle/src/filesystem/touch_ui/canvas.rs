//! Logical portrait coordinates, shared by paint and hit testing on PW5 and PW6.
use core::ops::Range;
use sinopia_core::{Frame, TextError, controls::bookshelf::Labels};
use sinopia_device::typography::SANS;

#[derive(Clone, Copy)]
pub struct Rect(pub usize, pub usize, pub usize, pub usize);
impl Rect {
    pub fn contains(self, x: usize, y: usize) -> bool {
        (self.0..self.0 + self.2).contains(&x) && (self.1..self.1 + self.3).contains(&y)
    }
}
pub struct Canvas<'a> {
    pub frame: &'a mut Frame,
    pub text: Labels<'a>,
    pub display: Labels<'a>,
}
impl<'a> Canvas<'a> {
    pub fn new(frame: &'a mut Frame, serif: &'a [u8]) -> Result<Self, TextError> {
        Ok(Self {
            frame,
            text: Labels::new(SANS)?,
            display: Labels::new(serif)?,
        })
    }
    fn x(&self, x: usize) -> usize {
        x * self.frame.width() / 1200
    }
    fn y(&self, y: usize) -> usize {
        y * self.frame.height() / 1600
    }
    fn size(&self, px: usize) -> f32 {
        px as f32 * self.frame.width() as f32 / 1200.
    }
    pub fn label(&mut self, px: usize, text: &str, x: Range<usize>, cy: usize, center: bool) {
        self.text.line(
            self.frame,
            self.size(px),
            text,
            self.x(x.start)..self.x(x.end),
            self.y(cy),
            center,
        )
    }
    pub fn title(&mut self, px: usize, text: &str, x: Range<usize>, cy: usize, center: bool) {
        self.display.line(
            self.frame,
            self.size(px),
            text,
            self.x(x.start)..self.x(x.end),
            self.y(cy),
            center,
        )
    }
    pub fn lines(&mut self, px: usize, text: &str, x: Range<usize>, cy: usize) {
        let n = self
            .display
            .fit(self.size(px), text, self.x(x.end) - self.x(x.start));
        if n == text.len() {
            self.title(px, text, x, cy, false);
        } else {
            self.title(px, text[..n].trim_end(), x.clone(), cy - px / 2, false);
            self.title(px, text[n..].trim_start(), x, cy + px / 2, false);
        }
    }
    fn pixels(&mut self, r: Rect, mut op: impl FnMut(&mut [u8])) {
        let x = self.x(r.0)..self.x(r.0 + r.2);
        let y = self.y(r.1)..self.y(r.1 + r.3);
        for row in self.frame.rows_mut().take(y.end).skip(y.start) {
            op(&mut row[x.clone()]);
        }
    }
    pub fn invert(&mut self, r: Rect) {
        self.pixels(r, |row| {
            for v in row {
                *v = 255 - *v;
            }
        });
    }
    pub fn fill(&mut self, r: Rect, c: u8) {
        self.pixels(r, |row| row.fill(c));
    }
    pub fn outline(&mut self, r: Rect, stroke: usize) {
        let Rect(x, y, w, h) = r;
        self.fill(Rect(x, y, w, stroke), 0);
        self.fill(Rect(x, y + h - stroke, w, stroke), 0);
        self.fill(Rect(x, y, stroke, h), 0);
        self.fill(Rect(x + w - stroke, y, stroke, h), 0);
    }
    pub fn button(&mut self, r: Rect, text: &str, solid: bool) {
        self.label(36, text, r.0 + 8..r.0 + r.2 - 8, r.1 + r.3 / 2, true);
        if solid {
            self.invert(r);
        } else {
            self.outline(r, 3);
        }
    }
    pub fn line(&mut self, a: (usize, usize), b: (usize, usize), s: usize) {
        let steps = a.0.abs_diff(b.0).max(a.1.abs_diff(b.1)).max(1);
        for i in 0..=steps {
            let x = (a.0 * (steps - i) + b.0 * i) / steps;
            let y = (a.1 * (steps - i) + b.1 * i) / steps;
            self.fill(Rect(x - s / 2, y - s / 2, s, s), 0);
        }
    }
    pub fn dots(&mut self, x: usize, y: usize) {
        for cx in [x - 22, x, x + 22] {
            self.disk(cx, y, 7);
        }
    }
    fn disk(&mut self, x: usize, y: usize, r: usize) {
        for j in 0..=2 * r {
            let d = (r * r - j.abs_diff(r).pow(2)).isqrt();
            self.fill(Rect(x - d, y + j - r, 2 * d + 1, 1), 0);
        }
    }
    pub fn cover(&mut self, cover: Option<&Frame>, r: Rect, title: &str) {
        let Rect(x, y, w, h) = r;
        self.fill(Rect(x + 6, y + 6, w, h), 165);
        self.fill(r, 255);
        if let Some(img) = cover {
            let (iw, ih) = (img.width(), img.height());
            let dw = self.x(w).min((self.y(h) * iw / ih).max(1));
            let dh = self.y(h).min((self.x(w) * ih / iw).max(1));
            let left = self.x(x) + (self.x(w) - dw) / 2;
            let top = self.y(y) + (self.y(h) - dh) / 2;
            for (j, row) in self.frame.rows_mut().skip(top).take(dh).enumerate() {
                for (i, v) in row[left..left + dw].iter_mut().enumerate() {
                    *v = img.gray_at(i * iw / dw, j * ih / dh);
                }
            }
        } else if w >= 300 {
            sinopia_core::controls::bookshelf::landscape(
                self.frame,
                self.x(x),
                self.y(y),
                self.x(w),
                self.y(h),
            );
        } else {
            // A typeset jacket for books without an embedded cover.
            let pad = w / 12;
            self.fill(Rect(x + pad / 2, y, 2, h), 0);
            let mut text = title;
            let px = w / 7;
            for n in 0..3 {
                let len = self.display.fit(self.size(px), text, self.x(w - 3 * pad));
                self.title(
                    px,
                    if n == 2 { text } else { text[..len].trim() },
                    x + 2 * pad..x + w - pad,
                    y + h / 6 + n * px,
                    true,
                );
                text = text[len..].trim_start();
                if text.is_empty() {
                    break;
                }
            }
            self.disk(x + w * 2 / 3, y + h * 58 / 100, w / 10);
            for i in 0..w - 2 * pad {
                let wave = (i * 4 / w) % 2;
                let t = (i * 4 % w).abs_diff(w / 2);
                let delta = t * t / (3 * w);
                let base = y + 2 * h / 3 + if wave == 0 { delta } else { w / 12 - delta };
                for j in 0..8 {
                    self.fill(Rect(x + pad + i, base + j * h / 36, 1, (w / 85).max(1)), 0);
                }
            }
        }
        self.outline(r, 2);
    }
    pub fn tab_icon(&mut self, index: usize, x: usize, y: usize) {
        match index {
            0 => {
                self.line((x - 29, y), (x, y - 26), 5);
                self.line((x, y - 26), (x + 29, y), 5);
                self.outline(Rect(x - 21, y, 43, 26), 4);
                self.fill(Rect(x - 17, y, 35, 5), 255);
                self.fill(Rect(x - 6, y + 9, 13, 17), 0);
            }
            1 => {
                self.outline(Rect(x - 25, y - 23, 14, 50), 4);
                self.outline(Rect(x - 8, y - 27, 13, 54), 4);
                self.line((x + 12, y - 20), (x + 23, y + 24), 9);
            }
            2 => {
                for (i, h) in [24, 42, 32, 55].into_iter().enumerate() {
                    self.fill(Rect(x - 27 + i * 15, y + 26 - h, 10, h), 0);
                }
            }
            _ => {
                for (i, dx) in [17, 39, 25].into_iter().enumerate() {
                    let cy = y - 20 + i * 21;
                    self.fill(Rect(x - 27, cy - 2, 54, 4), 0);
                    self.disk(x - 27 + dx, cy, 8);
                }
            }
        }
    }
}
