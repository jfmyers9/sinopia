use super::super::{Canvas, Face, Hit, Rect, canvas::mix};
use super::{Panel, excerpt, location};
use crate::notebook::{Color, Entry};
use sinopia_core::{Frame, Input, controls::draw_list, touch};

fn detail(entry: &Entry) -> String {
    let mut text = entry.note.clone();
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(excerpt(entry));
    text
}

impl Panel {
    pub(in crate::library) fn draw(
        &self,
        pixels: &mut [u32],
        width: usize,
        scale: f32,
        paper: u32,
        ink: u32,
    ) {
        let mut c = Canvas::new(pixels, width, scale, paper, ink);
        let w = c.w.min(1100);
        let x = (c.w - w) / 2 + 16;
        let w = w - 32;
        let y = c.h - 48;
        let right = x + w;
        let wide = w >= 560;
        let mut layout = self.layout.borrow_mut();
        layout.next = None;
        #[cfg(target_os = "macos")]
        {
            layout.scale = scale;
            layout.detail_end = 0;
        }
        layout.rows = if wide {
            ((y - 128) / 70).clamp(2, super::results::MAX_VISIBLE as i32) as usize
        } else {
            1
        };
        c.text(
            Rect(x, 9, w - 153, 38),
            "Notebook",
            26,
            Face::Serif,
            ink,
            false,
        );
        #[cfg(target_os = "macos")]
        let active = self.exporting();
        #[cfg(not(target_os = "macos"))]
        let active = false;
        c.button(
            Rect(right - 60, 14, 60, 30),
            if active { "Stop" } else { "Done" },
            false,
            Hit::Back,
        );
        #[cfg(target_os = "macos")]
        if !active && !self.searching() && self.data.len > 0 {
            c.button(
                Rect(right - 144, 14, 76, 30),
                "Export…",
                false,
                Hit::Options,
            );
        }
        let search = Rect(x, 56, w, 36);
        c.rect(
            search,
            8,
            if self.search.focused() {
                c.accent
            } else {
                c.line
            },
        );
        c.rect(Rect(x + 1, 57, w - 2, 34), 7, paper);
        c.hit(search, Hit::Search);
        let field = self.search.field();
        let label = if self.search.focused() {
            field.strip_prefix("Search   ").unwrap_or(&field)
        } else if self.search.query().is_empty() {
            "Search titles, notes and passages"
        } else {
            self.search.query()
        };
        c.label(
            Rect(x + 12, 56, w - 60, 36),
            label,
            14,
            if self.search.focused() { ink } else { c.muted },
        );
        if !self.search.query().is_empty() {
            c.button(Rect(right - 48, 60, 44, 28), "Clear", false, Hit::Clear);
        }
        let status_width = w - 83;
        #[cfg(target_os = "macos")]
        let mut status_width = status_width;
        #[cfg(target_os = "macos")]
        if self.data.skipped > 0 {
            status_width -= 91;
            c.button(
                Rect(x + status_width, 96, 86, 27),
                "Recover…",
                false,
                Hit::Manage(0),
            );
        }
        c.label(Rect(x, 96, status_width, 28), &self.status(), 13, c.muted);
        if self.data.len > 1 {
            c.button(
                Rect(right - 72, 96, 33, 27),
                "↑",
                false,
                Hit::Page(Input::Previous),
            );
            c.button(
                Rect(right - 33, 96, 33, 27),
                "↓",
                false,
                Hit::Page(Input::Next),
            );
        }
        let mut left = x;
        if wide {
            let list = w * 2 / 5;
            let first = self.selected / layout.rows * layout.rows;
            for line in 0..layout.rows {
                let index = line + first;
                let Some((book, e)) = self.row(index) else {
                    break;
                };
                let top = 132 + line as i32 * 70;
                let r = Rect(x, top, list - 12, 64);
                c.hit(r, Hit::Item(index));
                if index == self.selected {
                    c.rect(r, 7, mix(paper, c.accent, 0.12));
                }
                let tab = if e.mark.end.is_none() {
                    c.accent
                } else {
                    match e.color {
                        Color::Yellow => 0xd4a22b,
                        Color::Pink => 0xdb7599,
                        Color::Green => 0x3c9b75,
                        Color::Blue => 0x4994cc,
                    }
                };
                c.rect(Rect(x + 5, top + 10, 4, 44), 2, tab);
                c.text(
                    Rect(x + 17, top + 7, list - 38, 24),
                    &book.title,
                    14,
                    Face::Strong,
                    ink,
                    false,
                );
                let preview = if e.note.is_empty() {
                    excerpt(e)
                } else {
                    &e.note
                };
                c.label(Rect(x + 17, top + 31, list - 38, 25), preview, 13, c.muted);
            }
            c.rect(Rect(x + list, 130, 1, y - 136), 0, c.line);
            left += list + 18;
        }
        let space = right - left;
        if let Some((book, e)) = self.row(self.selected) {
            let category = if e.mark.end.is_none() {
                "Bookmark"
            } else if e.quote.is_empty() {
                "Preview"
            } else {
                e.color.label()
            };
            c.text(
                Rect(left, 129, space, 31),
                &book.title,
                21,
                Face::Serif,
                ink,
                false,
            );
            c.label(
                Rect(left, 160, space, 22),
                &format!("{category}  ·  {}", location(e)),
                13,
                c.muted,
            );
            let text = detail(e);
            let mut at = self.detail;
            let mut top = 192;
            while top + 22 <= y - 5 && at < text.len() {
                let in_note = at < e.note.len();
                let face = if in_note { Face::Body } else { Face::Serif };
                let color = if in_note { c.accent } else { ink };
                let size = if in_note { 15 } else { 17 };
                let rest = &text[at..];
                let end = c.line_end(rest, space, size, face);
                c.text(
                    Rect(left, top, space, 22),
                    rest[..end].trim_end(),
                    size,
                    face,
                    color,
                    false,
                );
                at += end;
                top += 22;
            }
            #[cfg(target_os = "macos")]
            {
                layout.detail_end = at;
            }
            if at < text.len() {
                layout.next = Some(at);
            }
            if !layout.pages.is_empty() {
                c.button(Rect(left, y, 34, 32), "←", false, Hit::Info(0));
            }
            if layout.next.is_some() {
                c.button(Rect(left + 40, y, 34, 32), "→", false, Hit::Info(1));
            }
            if book.path.is_some() {
                c.button(
                    Rect(right - 132, y, 132, 32),
                    "Open passage",
                    true,
                    Hit::Open(0),
                );
            } else {
                c.label(
                    Rect(left + 80, y, space - 80, 32),
                    "Outside this library",
                    13,
                    c.muted,
                );
            }
        } else if !self.searching() && self.error.is_none() {
            c.label(
                Rect(left, 140, space, 30),
                if self.query.is_empty() {
                    "Save a highlight or bookmark while reading."
                } else {
                    "Try another search."
                },
                14,
                c.muted,
            );
        }
        layout.hits = c.hits;
    }
    pub(in crate::library) fn draw_fixed(&self, frame: &mut Frame) {
        frame.clear();
        let mut layout = self.layout.borrow_mut();
        #[cfg(target_os = "macos")]
        {
            layout.hits.clear();
            layout.detail_end = 0;
        }
        let mut lines = vec![
            if self.search.focused() {
                self.search.field()
            } else {
                "Search".into()
            },
            self.status(),
        ];
        if let Some((book, e)) = self.row(self.selected) {
            lines.extend([book.title.clone(), location(e)]);
            let text = detail(e);
            let end = text.floor_char_boundary((self.detail + 18).min(text.len()));
            #[cfg(target_os = "macos")]
            {
                layout.detail_end = end;
            }
            lines.push(text[self.detail..end].into());
            layout.next = (end < text.len()).then_some(end);
            lines.push("Open passage".into());
        }
        lines.push("Back".into());
        let labels: Vec<_> = lines.iter().map(String::as_str).collect();
        let _ = draw_list(
            frame,
            crate::DEFAULT_FONT,
            "Notebook",
            &labels,
            if self.search.focused() {
                0
            } else {
                labels.len().saturating_sub(2)
            },
        );
    }
    pub(super) fn fixed_hit(&self, frame: &Frame, x: u16, y: u16) -> Option<Hit> {
        let n = if self.data.len == 0 { 3 } else { 7 };
        match touch::list_row(frame, n, x, y)? {
            0 => Some(Hit::Search),
            i if i == n - 1 => Some(Hit::Back),
            4 => Some(Hit::Info(1)),
            5 => Some(Hit::Open(0)),
            _ => None,
        }
    }
}
