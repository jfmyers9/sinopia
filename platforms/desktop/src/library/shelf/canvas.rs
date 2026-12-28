//! The resizable desktop paints directly into the host RGB buffer, in points.
//! The fixed panel renderer and its grayscale framebuffer stay independent.
use super::{Hit, Rect};
use ab_glyph::{Font, FontRef, ScaleFont, point};

pub type Color = u32;
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = (t.clamp(0., 1.) * 256.) as u32;
    let channel =
        |shift: u32| ((((a >> shift) & 255) * (256 - t) + ((b >> shift) & 255) * t) >> 8) << shift;
    channel(16) | channel(8) | channel(0)
}

#[derive(Clone, Copy)]
pub enum Face {
    Body,
    Strong,
    Serif,
}
pub struct Canvas<'a> {
    pub w: i32,
    pub h: i32,
    pub paper: Color,
    pub ink: Color,
    pub muted: Color,
    pub line: Color,
    pub accent: Color,
    pub fill: Color,
    pub(super) hits: Vec<(Rect, Hit)>,
    pub scale: f32,
    pixels: &'a mut [u32],
    width: usize,
    sans: FontRef<'static>,
    serif: FontRef<'static>,
}

impl<'a> Canvas<'a> {
    pub fn new(pixels: &'a mut [u32], width: usize, scale: f32, paper: Color, ink: Color) -> Self {
        pixels.fill(paper);
        Self::overlay(pixels, width, scale, paper, ink)
    }

    pub fn overlay(
        pixels: &'a mut [u32],
        width: usize,
        scale: f32,
        paper: Color,
        ink: Color,
    ) -> Self {
        let accent = if paper < ink { 0x78b8ff } else { 0x205ba5 };
        Self {
            w: (width as f32 / scale) as i32,
            h: ((pixels.len() / width) as f32 / scale) as i32,
            scale,
            pixels,
            width,
            paper,
            ink,
            accent,
            muted: mix(paper, ink, 0.67),
            line: mix(paper, ink, 0.16),
            fill: mix(paper, ink, 0.058),
            hits: Vec::new(),
            sans: FontRef::try_from_slice(sinopia_fonts::SANS).unwrap(),
            serif: FontRef::try_from_slice(sinopia_fonts::SERIF).unwrap(),
        }
    }
    pub(super) fn hit(&mut self, r: Rect, action: Hit) {
        self.hits.push((r, action));
    }
    fn px(&self, n: i32) -> i32 {
        (n as f32 * self.scale).round() as i32
    }
    fn bounds(&self, r: Rect) -> (usize, usize, usize, usize) {
        let x = |n| self.px(n).clamp(0, self.width as i32) as usize;
        let y = |n| self.px(n).clamp(0, (self.pixels.len() / self.width) as i32) as usize;
        (x(r.0), y(r.1), x(r.0 + r.2), y(r.1 + r.3))
    }
    pub fn rect(&mut self, r: Rect, radius: i32, color: Color) {
        if r.2 <= 0 || r.3 <= 0 {
            return;
        }
        let (x, y, end, bottom) = self.bounds(r);
        let rad = (self.px(radius) as usize)
            .min((end - x) / 2)
            .min((bottom - y) / 2);
        for j in y..bottom {
            let d = rad.saturating_sub((j - y).min(bottom - 1 - j));
            let inset = if d == 0 {
                0
            } else {
                rad - ((rad * rad) as f32 - (d as f32 - 0.5).powi(2))
                    .sqrt()
                    .round() as usize
            };
            self.pixels[j * self.width + x + inset..j * self.width + end - inset].fill(color);
        }
    }
    pub fn image(&mut self, r: Rect, width: usize, height: usize, pixels: &[u32]) {
        let (x, y, end, bottom) = self.bounds(r);
        for j in y..bottom {
            let row = (j - y) * height / (bottom - y);
            for i in x..end {
                self.pixels[j * self.width + i] = pixels[row * width + (i - x) * width / (end - x)];
            }
        }
    }
    // Wrap before rendering with the same font and scale as text().
    pub fn line_end(&self, text: &str, width: i32, size: i32, face: Face) -> usize {
        self.line_fitter(width, size, face)(text)
    }
    // Keep the measurement independent of the mutable painting surface.
    pub fn line_fitter(&self, width: i32, size: i32, face: Face) -> impl Fn(&str) -> usize + use<> {
        let font = if matches!(face, Face::Serif) {
            self.serif.clone()
        } else {
            self.sans.clone()
        };
        let font = font.into_scaled(size as f32 * self.scale * 1.13);
        let available = self.px(width - 2) as f32;
        move |text: &str| {
            let mut remaining = available;
            let mut last = 0;
            for (i, ch) in text.char_indices() {
                if ch == '\n' {
                    return i + 1;
                }
                remaining -= font.h_advance(font.glyph_id(if ch.is_control() { ' ' } else { ch }));
                if remaining < 0. || i >= 510 {
                    return if last > 0 {
                        last
                    } else if i == 0 {
                        ch.len_utf8()
                    } else {
                        i
                    };
                }
                if ch.is_whitespace() {
                    last = i + ch.len_utf8();
                }
            }
            text.len()
        }
    }
    // One line, ellipsized at a glyph boundary. Rect height centers the line.
    pub fn text(&mut self, r: Rect, text: &str, size: i32, face: Face, color: Color, center: bool) {
        let font = if matches!(face, Face::Serif) {
            &self.serif
        } else {
            &self.sans
        };
        let font = font.as_scaled(size as f32 * self.scale * 1.13);
        let max = self.px(r.2 - 2) as f32;
        if max <= 0. {
            return;
        }
        let mut glyphs = Vec::new();
        let mut length = 0.;
        let dots = font.scaled_glyph('…');
        for ch in text.chars().take(512) {
            let glyph = font.scaled_glyph(if ch.is_control() { ' ' } else { ch });
            let width = font.h_advance(glyph.id);
            if length + width > max {
                let dw = font.h_advance(dots.id);
                while length + dw > max {
                    let Some((_, before)) = glyphs.pop() else {
                        return;
                    };
                    length = before;
                }
                glyphs.push((dots, length));
                length += dw;
                break;
            }
            glyphs.push((glyph, length));
            length += width;
        }
        let x = self.px(r.0) as f32 + if center { (max - length) * 0.5 } else { 0. };
        let y = (self.px(r.1) as f32
            + (self.px(r.3) as f32 + font.ascent() + font.descent()) * 0.5)
            .round();
        let weight = if matches!(face, Face::Strong) {
            (self.scale * 0.6).round().max(1.) as usize
        } else {
            0
        };
        for (mut glyph, offset) in glyphs {
            glyph.position = point(x + offset, y);
            if let Some(outline) = font.outline_glyph(glyph) {
                let min = outline.px_bounds().min;
                outline.draw(|dx, dy, alpha| {
                    let (x, y) = (min.x as i32 + dx as i32, min.y as i32 + dy as i32);
                    if x < 0 || y < 0 || x as usize + weight >= self.width {
                        return;
                    }
                    for k in 0..=weight {
                        if let Some(px) = self
                            .pixels
                            .get_mut(y as usize * self.width + x as usize + k)
                        {
                            *px = mix(*px, color, alpha);
                        }
                    }
                });
            }
        }
    }
    pub fn label(&mut self, r: Rect, text: &str, size: i32, color: Color) {
        self.text(r, text, size, Face::Body, color, false)
    }
    pub(super) fn button(&mut self, r: Rect, label: &str, active: bool, hit: Hit) {
        self.hit(r, hit);
        self.rect(r, 7, if active { self.accent } else { self.fill });
        self.text(
            r,
            label,
            13,
            Face::Strong,
            if active { self.paper } else { self.ink },
            true,
        );
    }
    pub(super) fn more(&mut self, r: Rect, hit: Hit) {
        self.hit(r, hit);
        for offset in [-6, 0, 6] {
            self.rect(
                Rect(r.0 + r.2 / 2 + offset - 2, r.1 + r.3 / 2 - 2, 4, 4),
                2,
                self.muted,
            );
        }
    }
}
