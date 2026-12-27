//! Draw over an already rendered page. Reuse the caller's single frame.
use super::*;
use sinopia_core::controls::{bookshelf::Labels, labels::draw};

#[derive(Clone, Debug, Default)]
pub(super) struct Geometry {
    width: usize,
    height: usize,
    top: usize,
    row: usize,
    first: usize,
    count: usize,
    per: usize,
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
        let Ok(labels) = Labels::new(font) else {
            return;
        };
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
            g.per = (h / row - 2).min(9);
            g.first = self.selected() / g.per * g.per;
            g.count = (self.active.links().len() - g.first).min(g.per);
            let controls = usize::from(self.active.links().len() > g.per);
            g.top = h - (g.count + 1 + controls) * row;
        } else {
            // Short notes leave the source visible. Longer notes use the
            // full viewport, with one forward scan per displayed page.
            let mut chars = self.text();
            let mut lines = 0;
            while !chars.is_empty() && lines * line < h / 2 {
                let n = labels.fit(size as f32, chars, w - 2 * pad);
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
        // Avoid leaving the upper half of a line at the panel boundary.
        let edge = g.top.saturating_sub(6);
        let cut = (edge.saturating_sub(line * 2)..edge)
            .rev()
            .find(|&y| {
                frame.pixels()[y * frame.stride()..(y + 1) * frame.stride()]
                    .iter()
                    .all(|b| *b == 255)
            })
            .unwrap_or(edge);
        for pixels in frame.rows_mut().skip(cut) {
            pixels.fill(255);
        }
        rule(frame, g.top, w);
        let small = size.min(w / 16).min(row / 2);
        let button = |frame: &mut Frame, label: &str, left: usize, right: usize, top: usize| {
            let inset = (row / 8).min((right - left) / 8);
            let (a, b) = (left + inset, right - inset);
            for x in a..b {
                frame.set_gray(x, top + inset, 0);
                frame.set_gray(x, top + row - inset - 1, 0);
            }
            for y in top + inset..top + row - inset {
                frame.set_gray(a, y, 0);
                frame.set_gray(b - 1, y, 0);
            }
            labels.line(
                frame,
                small as f32,
                label,
                a + 2..b - 2,
                top + row / 2,
                true,
            );
        };
        let nested_list =
            self.active.listing && matches!(*self.active.content, Content::Preview(_));
        let back = if self.trail.is_empty() && !nested_list {
            "Close"
        } else {
            "Back"
        };
        button(frame, back, 0, w / 4, g.top);
        labels.line(
            frame,
            small as f32,
            self.title(),
            w / 4..w * 3 / 4,
            g.top + row / 2,
            true,
        );
        if self.target().is_some() {
            button(frame, "Go to", w * 3 / 4, w, g.top);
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
            if g.first > 0 {
                button(frame, "Previous", 0, w / 3, h - row);
            }
            if g.first + g.count < self.active.links().len() {
                button(frame, "Next", w * 2 / 3, w, h - row);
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
                button(frame, "Previous", 0, w / 3, h - row);
            }
            if !self.active.links().is_empty() {
                button(frame, "Links", w / 3, w * 2 / 3, h - row);
            }
            if g.next.is_some() {
                button(frame, "Next", w * 2 / 3, w, h - row);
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
            if x < g.width / 3 && g.first > 0 {
                self.active.choice = g.first - g.per;
            }
            if x >= g.width * 2 / 3 && g.first + g.count < self.active.links().len() {
                self.active.choice = g.first + g.count;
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
