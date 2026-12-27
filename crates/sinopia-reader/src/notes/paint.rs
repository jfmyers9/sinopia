//! Draw over an already rendered page. Reuse the caller's single frame.
use super::*;
use sinopia_core::controls::labels::{draw, measure};

#[derive(Clone, Debug, Default)]
pub(super) struct Geometry {
    width: usize,
    height: usize,
    top: usize,
    row: usize,
    first: usize,
    count: usize,
    pub(super) next: Option<usize>,
}

fn rule(frame: &mut Frame, y: usize, w: usize) {
    for x in 0..w {
        frame.set_gray(x, y, 0);
    }
}

impl Panel {
    pub fn draw(&mut self, frame: &mut Frame, font: &[u8], size: u16) {
        let (w, h) = (frame.width(), frame.height());
        if w < 96 || h < 120 {
            return;
        }
        let size = (usize::from(size) * 9 / 10).clamp(14, (w / 10).min(h / 8).max(14));
        let row = (size * 2 + 8).min(h / 4);
        let pad = (w / 24).max(5);
        let line = size * 5 / 4;
        let mut g = Geometry {
            width: w,
            height: h,
            row,
            ..Default::default()
        };
        if self.active.listing {
            let per = (h / row - 1).min(9);
            g.first = self.selected() / per * per;
            g.count = (self.active.links().len() - g.first).min(per);
            g.top = h - (g.count + 1) * row;
        } else {
            // Short notes leave the source visible. Longer notes use the
            // full viewport, with one forward scan per displayed page.
            let mut chars = self.text();
            let mut lines = 0;
            while !chars.is_empty() && lines * line < h / 2 {
                let n = measure(font, chars, size, w - 2 * pad);
                if n == 0 {
                    break;
                }
                chars = &chars[n..];
                lines += 1;
            }
            if chars.is_empty()
                && self.active.offset == 0
                && lines * line + 2 * row + 2 * pad <= h * 2 / 3
            {
                g.top = h - (lines * line + 2 * row + 2 * pad);
            }
        }
        for pixels in frame.rows_mut().skip(g.top) {
            pixels.fill(255);
        }
        rule(frame, g.top, w);
        let small = size.min(w / 16).min(row / 2);
        let label_y = g.top + (row - small) / 2;
        let back = if self.trail.is_empty()
            && !(self.active.listing
                && self.target().is_none()
                && !matches!(*self.active.content, Content::List(_)))
        {
            "Close"
        } else {
            "Back"
        };
        draw(frame, font, back, pad, label_y, small, w / 4);
        draw(frame, font, self.title(), w / 4, label_y, small, w * 3 / 4);
        if self.target().is_some() {
            draw(
                frame,
                font,
                "Go to",
                w * 3 / 4 + pad / 2,
                label_y,
                small,
                w - pad / 2,
            );
        }
        rule(frame, g.top + row - 1, w);
        if self.active.listing {
            for (i, label) in self.items().skip(g.first).take(g.count).enumerate() {
                let top = g.top + (i + 1) * row;
                if self.selected() == g.first + i {
                    for y in top..top + row {
                        for x in 0..pad / 2 {
                            frame.set_gray(x, y, 0);
                        }
                    }
                }
                draw(
                    frame,
                    font,
                    label,
                    pad,
                    top + (row - size) / 2,
                    size,
                    w - pad,
                );
                rule(frame, top + row - 1, w);
            }
        } else {
            let mut at = self.active.offset;
            let mut y = g.top + row + pad;
            while y + line <= h - row && at < self.text().len() {
                let n = draw(frame, font, &self.text()[at..], pad, y, size, w - pad);
                if n == 0 {
                    break;
                }
                at += n;
                y += line;
            }
            if at < self.text().len() {
                g.next = Some(at);
            }
            rule(frame, h - row, w);
            let y = h - row + (row - small) / 2;
            if self.active.offset > 0 {
                draw(frame, font, "Previous", pad, y, small, w / 3);
            }
            if !self.active.links().is_empty() {
                draw(frame, font, "Links", w * 5 / 12, y, small, w * 2 / 3);
            }
            if g.next.is_some() {
                draw(frame, font, "Next", w * 3 / 4, y, small, w - pad);
            } else if self.truncated() {
                draw(frame, font, "Excerpt", w * 2 / 3, y, small, w);
            }
        }
        self.view = g;
    }
    pub fn tap(&mut self, reader: &TextReader<'_>, x: u16, y: u16) -> Action {
        let (x, y) = (usize::from(x), usize::from(y));
        let g = &self.view;
        if x >= g.width || y >= g.height {
            return Action::Stay;
        }
        if y < g.top {
            return Action::Close;
        }
        if y < g.top + g.row {
            if x < g.width / 4 {
                return self.back();
            }
            if x >= g.width * 3 / 4
                && let Some(position) = self.target()
            {
                return Action::Jump(position);
            }
        } else if self.active.listing {
            let index = (y - g.top) / g.row - 1;
            if index < g.count {
                return self.choose(reader, g.first + index);
            }
        } else if y >= g.height - g.row {
            return if x < g.width / 3 {
                self.command(reader, Command::Up)
            } else if x >= g.width * 2 / 3 {
                self.command(reader, Command::Down)
            } else {
                self.links()
            };
        }
        Action::Stay
    }
}
