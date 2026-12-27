//! Draw over an already rendered page. Reuse the caller's single frame.
use super::*;
use sinopia_core::controls::bookshelf::Labels;

#[derive(Clone, Debug, Default)]
pub(super) struct Geometry {
    width: usize,
    height: usize,
    top: usize,
    row: usize,
    footer_height: usize,
    ui: usize,
    first: usize,
    count: usize,
    per: usize,
    // Page starts in the bounded UTF-8 preview, never offsets into the EPUB.
    pages: Vec<u16>,
    scale: f32,
    step: usize,
    paragraph_gap: usize,
}

impl Geometry {
    fn page(&self, offset: usize) -> usize {
        self.pages
            .partition_point(|&start| usize::from(start) <= offset)
            .saturating_sub(1)
    }

    pub(super) fn adjacent(&self, offset: usize, next: bool) -> Option<usize> {
        let i = self.page(offset);
        self.pages
            .get(if next { i + 1 } else { i.checked_sub(1)? })
            .copied()
            .map(usize::from)
    }

    fn pad(&self) -> usize {
        (self.width / 18).min(self.height / 16)
    }

    // Measurement and drawing must advance by exactly the same bytes
    // and pixels. A paragraph gap is only paid if another line follows.
    fn line(&self, labels: &Labels<'_>, text: &str) -> (usize, usize) {
        let (n, paragraph) = labels.fit_epub(self.scale, text, self.width - 2 * self.pad());
        (
            n,
            self.step + if paragraph { self.paragraph_gap } else { 0 },
        )
    }

    // Measure once per note or reflow. Turning a page only wraps the visible
    // lines. At most NOTE_BYTES starts fit, even with one grapheme per page.
    fn paginate(&mut self, labels: &Labels<'_>, text: &str, needs_footer: bool) -> Result<(), ()> {
        let pad = self.pad();
        let available = self.height - 2 * (self.row + pad);
        let mut at = 0;
        let mut y = 0;
        let mut body = 0;
        while at < text.len() {
            if at == 0 || y + self.scale as usize > available {
                at = text.len() - text[at..].trim_start().len();
                if at == text.len() {
                    break;
                }
                self.pages.try_reserve(1).map_err(|_| ())?;
                self.pages.push(u16::try_from(at).map_err(|_| ())?);
                y = 0;
            }
            let (n, advance) = self.line(labels, &text[at..]);
            if n == 0 {
                return Err(());
            }
            body = y + self.scale as usize;
            at += n;
            y += advance;
        }
        if !needs_footer && self.pages.len() <= 1 {
            self.footer_height = 0;
        }
        let height = body + self.row + self.footer_height + 2 * pad;
        if self.pages.len() <= 1 && height <= self.height * 2 / 3 {
            self.top = self.height - height;
        }
        Ok(())
    }

    fn button(
        &self,
        labels: &Labels<'_>,
        frame: &mut Frame,
        label: &str,
        bounds: core::ops::Range<usize>,
        top: usize,
    ) {
        let (left, right) = (bounds.start, bounds.end);
        let row = self.row;
        let ui = self.ui;
        let inset = (row / 9).min((right - left) / 8);
        let (a, b) = (left + inset, right - inset);
        let next = label == ">";
        let ink = if next { 255 } else { 0 };
        if next {
            for y in top + inset..top + row - inset {
                for x in a..b {
                    frame.set_gray(x, y, 0);
                }
            }
        } else {
            for x in a..b {
                frame.set_gray(x, top + inset, 0);
                frame.set_gray(x, top + row - inset - 1, 0);
            }
            for y in top + inset..top + row - inset {
                frame.set_gray(a, y, 0);
                frame.set_gray(b - 1, y, 0);
            }
        }
        if next || label == "<" {
            let r = (row / 6).min((b - a) / 4);
            for dy in 0..=2 * r {
                let dx = dy.abs_diff(r);
                let mid = (a + b) / 2;
                let x = if next {
                    mid + r / 2 - dx
                } else {
                    mid + dx - r / 2
                };
                for t in 0..(r / 3).max(1) {
                    frame.set_gray(x + t, top + row / 2 + dy - r, ink);
                }
            }
        } else {
            labels.line(frame, ui as f32, label, a + 2..b - 2, top + row / 2, true);
        }
    }
}

fn rule(frame: &mut Frame, y: usize, w: usize) {
    for x in 0..w {
        frame.set_gray(x, y, 0);
    }
}

#[derive(Clone, Copy)]
enum Control {
    Previous,
    Count,
    Links,
    Next,
}

// Use the same bounds for painting and touch. Center the only item
// when a note has either nested links or a page count.
fn footer(width: usize, links: bool, paged: bool) -> impl Iterator<Item = (Control, usize, usize)> {
    use Control::*;
    let edges = match (links, paged) {
        (true, true) => [0, 25, 50, 75, 100],
        (true, false) => [0, 33, 33, 67, 100],
        (false, _) => [0, 25, 75, 75, 100],
    };
    [Previous, Count, Links, Next]
        .into_iter()
        .enumerate()
        .map(move |(i, action)| (action, width * edges[i] / 100, width * edges[i + 1] / 100))
        .filter(|&(_, a, b)| b > a)
}

impl Panel {
    pub fn draw(&mut self, frame: &mut Frame, reader: &TextReader<'_>) {
        let (w, h) = (frame.width(), frame.height());
        if w < 96 || h < 120 {
            return;
        }
        let Ok(labels) = Labels::new(reader.body_font()) else {
            return;
        };
        let (body, gap) = reader.body_line_metrics();
        let scale = body.min((h / 4) as f32);
        let step = scale as usize + usize::from(scale > scale as usize as f32) + gap.min(h);
        let ui = (w / 16).clamp(14, 54).min(h / 9);
        let row = (ui * 2 + 10).min(h / 4);
        let mut g = Geometry {
            width: w,
            height: h,
            row,
            footer_height: row,
            ui,
            scale,
            step,
            paragraph_gap: usize::from(reader.layout_options().paragraph_gap),
            ..Default::default()
        };
        let pad = g.pad();
        if self.active.listing {
            g.per = (h / row - 2).min(9);
            g.first = self.selected() / g.per * g.per;
            g.count = (self.active.links().len() - g.first).min(g.per);
            let controls = usize::from(self.active.links().len() > g.per);
            g.top = h - (g.count + 1 + controls) * row;
        } else if self.view.width == w
            && self.view.height == h
            && self.view.paragraph_gap == g.paragraph_gap
            && self.view.step == step
            && self.view.scale == scale
            && !self.view.pages.is_empty()
        {
            g = core::mem::take(&mut self.view);
        } else if g
            .paginate(
                &labels,
                self.text(),
                self.truncated() || !self.active.links().is_empty(),
            )
            .is_err()
        {
            self.active = Layer::new(Content::Message(UNAVAILABLE));
            g.pages.clear();
            g.top = 0;
        }
        // Avoid leaving the upper half of a line at the panel boundary.
        let edge = g.top.saturating_sub(6);
        let cut = (edge.saturating_sub(step * 2)..edge)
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
        let button = |frame: &mut Frame, label: &str, left: usize, right: usize, top: usize| {
            g.button(&labels, frame, label, left..right, top);
        };
        let nested_list =
            self.active.listing && matches!(*self.active.content, Content::Preview(_));
        let back = if self.trail.is_empty() && !nested_list {
            "Close"
        } else {
            "Back"
        };
        button(frame, back, 0, w / 4, g.top);
        let numbered = self
            .active
            .number
            .filter(|_| self.title() == "Footnote")
            .map(|n| alloc::format!("Footnote {n}"));
        labels.line(
            frame,
            ui as f32,
            numbered.as_deref().unwrap_or(self.title()),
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
                labels.line(frame, ui as f32, label, pad..w - pad, top + row / 2, false);
                rule(frame, top + row - 1, w);
            }
            if g.first > 0 {
                button(frame, "Previous", 0, w / 3, h - row);
            }
            if g.first + g.count < self.active.links().len() {
                button(frame, "Next", w * 2 / 3, w, h - row);
            }
        } else {
            let page = g.page(self.active.offset);
            let mut at = g.pages.get(page).copied().unwrap_or(0) as usize;
            let end = g
                .pages
                .get(page + 1)
                .map_or(self.text().len(), |&n| usize::from(n));
            let mut y = g.top + row + pad;
            while at < end && y + scale as usize <= h - g.footer_height - pad {
                let (n, advance) = g.line(&labels, &self.text()[at..]);
                if n == 0 {
                    break;
                }
                labels.line(
                    frame,
                    scale,
                    self.text()[at..at + n].trim_end(),
                    pad..w - pad,
                    y + scale as usize / 2,
                    false,
                );
                at += n;
                y += advance;
            }
            if g.footer_height == 0 {
                self.view = g;
                return;
            }
            rule(frame, h - row, w);
            for (action, a, b) in footer(w, !self.active.links().is_empty(), g.pages.len() > 1) {
                let label = match action {
                    Control::Previous if page > 0 => "<",
                    Control::Next if page + 1 < g.pages.len() => ">",
                    Control::Next if self.truncated() => {
                        labels.line(
                            frame,
                            (ui * 3 / 4) as f32,
                            "Excerpt",
                            a..b,
                            h - row / 2,
                            true,
                        );
                        continue;
                    }
                    Control::Count if g.pages.len() > 1 => {
                        let count = alloc::format!("{}/{}", page + 1, g.pages.len());
                        labels.line(frame, ui as f32, &count, a..b, h - row / 2, true);
                        continue;
                    }
                    Control::Links => "Links",
                    _ => continue,
                };
                button(frame, label, a, b, h - row);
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
        } else if y >= g.height - g.footer_height
            && let Some((action, _, _)) =
                footer(g.width, !self.active.links().is_empty(), g.pages.len() > 1)
                    .find(|&(_, a, b)| (a..b).contains(&x))
        {
            match action {
                Control::Previous => return self.command(reader, Command::Up),
                Control::Next => return self.command(reader, Command::Down),
                Control::Links => return self.links(),
                Control::Count => return Action::Stay,
            }
        }
        Action::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::{PixelFormat, TextStyle};

    fn preview(text: &str) -> Panel {
        Panel::new(Content::Preview(ReferencePreview {
            text: text.into(),
            links: Vec::new(),
            target: None,
            footnote: true,
            truncated: false,
        }))
    }

    #[test]
    fn changing_only_the_paragraph_gap_remeasures_notes_and_page_breaks() {
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let reader = TextReader::new(
            "Source",
            super::super::tests::FONT,
            &frame,
            TextStyle::new(24),
        )
        .unwrap();
        let mut short = preview("One\nTwo\n\nThree");
        let mut long = preview(&"One\nTwo\n\n".repeat(60));
        short.draw(&mut frame, &reader);
        long.draw(&mut frame, &reader);
        let top = short.view.top;
        let pages = long.view.pages.len();
        long.command(&reader, Command::Down);
        let at = long.active.offset;

        let spaced = reader
            .with_layout(sinopia_core::LayoutOptions {
                paragraph_gap: 16,
                ..Default::default()
            })
            .unwrap();
        short.draw(&mut frame, &spaced);
        long.draw(&mut frame, &spaced);
        assert_eq!(short.view.top + 16, top);
        assert!(long.view.pages.len() > pages);
        assert_eq!(long.active.offset, at);
        for &start in &long.view.pages {
            assert!(!long.text()[usize::from(start)..].starts_with('\n'));
        }
    }

    #[test]
    fn note_uses_the_body_scale_and_spacing_and_reflows_at_the_reading_byte() {
        for format in [PixelFormat::Mono1, PixelFormat::Gray8] {
            let mut frame = Frame::with_format(480, 800, format, 480 * 800).unwrap();
            let mut style = TextStyle::new(28);
            style.line_gap = 13;
            let reader =
                TextReader::new("Source", super::super::tests::FONT, &frame, style).unwrap();
            let mut short = preview("A single line.");
            short.draw(&mut frame, &reader);
            let (body, gap) = reader.body_line_metrics();
            assert_eq!(short.view.scale, body);
            assert_eq!(
                short.view.step,
                body as usize + usize::from(body > body as usize as f32) + gap
            );
            assert!(short.view.top > 400);
            assert_eq!(short.view.footer_height, 0);
            assert_eq!(
                short.tap(&reader, 420, short.view.top as u16 + 30),
                Action::Stay
            );
            let mut note = preview(&"Thé tide rose at the quay.\n\n".repeat(100));
            note.draw(&mut frame, &reader);
            assert_eq!(note.view.top, 0);
            assert!(note.view.pages.len() > 3);
            let starts = note.view.pages.clone();
            for _ in 0..3 {
                note.command(&reader, Command::Down);
            }
            let at = note.active.offset;
            assert_eq!(at, usize::from(starts[3]));
            // The page counter is inert. A larger book size still reflows
            // around the current byte when the containing reader changes.
            assert_eq!(note.tap(&reader, 310, 760), Action::Stay);
            let larger = TextReader::new(
                "Source",
                super::super::tests::FONT,
                &frame,
                TextStyle::new(36),
            )
            .unwrap();
            note.draw(&mut frame, &larger);
            assert_eq!(note.view.scale, larger.body_line_metrics().0);
            assert_eq!(note.active.offset, at);
            assert!(
                note.view
                    .pages
                    .iter()
                    .all(|&n| note.text().is_char_boundary(usize::from(n)))
            );
            note.draw(&mut frame, &reader);
            assert_eq!(note.view.pages, starts);
            assert_eq!(note.view.page(at), 3);
        }
    }
}
