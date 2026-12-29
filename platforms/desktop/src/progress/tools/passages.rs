//! The window keeps a filtered list beside a read-only preview. Selection
//! changes here never navigate the reader. Only Go to passage commits the jump.
use super::*;
use crate::library::shelf::{
    Rect,
    canvas::{Canvas, Face},
};

#[derive(Clone, Copy)]
pub(super) struct Layout {
    w: i32,
    h: i32,
    scale: f32,
    left: i32,
    right: i32,
    split: i32,
    pub(super) rows: usize,
}

impl Layout {
    fn new(w: i32, h: i32, scale: f32) -> Self {
        let left = 28.max((w - 1160) / 2);
        let right = w - left;
        Self {
            w,
            h,
            scale,
            left,
            right,
            split: left + ((right - left) * 42 / 100).min(440),
            rows: ((h - 224) / 76) as usize,
        }
    }
    fn tab(self, i: usize) -> Rect {
        let x = self.left + [0, 110, 262][i];
        Rect(x, 89, [102, 144, 146][i], 39)
    }
    fn cancel(self) -> Rect {
        Rect(self.w / 2 + 32, self.h / 2 + 82, 104, 40)
    }
    fn confirm(self) -> Rect {
        Rect(self.w / 2 + 148, self.h / 2 + 82, 112, 40)
    }
    fn close(self) -> Rect {
        Rect(self.right - 132, 23, 132, 38)
    }
    #[cfg(target_os = "macos")]
    fn export(self) -> Rect {
        Rect(self.right - 255, 23, 112, 38)
    }
    fn row(self, i: usize) -> Rect {
        Rect(
            self.left,
            151 + 76 * i as i32,
            self.split - self.left - 16,
            72,
        )
    }
    fn previous(self) -> Rect {
        Rect(self.left, self.h - 58, 90, 35)
    }
    fn next(self) -> Rect {
        Rect(self.split - 96, self.h - 58, 80, 35)
    }
    fn open(self) -> Rect {
        Rect(self.right - 142, self.h - 60, 142, 40)
    }
    fn edit(self) -> Rect {
        Rect(self.split + 24, self.h - 60, 94, 40)
    }
    fn remove(self) -> Rect {
        Rect(self.split + 125, self.h - 60, 94, 40)
    }
}

fn button(c: &mut Canvas<'_>, rect: Rect, label: &str, active: bool) {
    c.rect(rect, 7, if active { c.accent } else { c.fill });
    c.text(
        rect,
        label,
        14,
        Face::Strong,
        if active { c.paper } else { c.ink },
        true,
    );
}

fn preview(c: &mut Canvas<'_>, area: Rect, mut text: &str, size: i32, face: Face) -> i32 {
    let Rect(x, y, w, h) = area;
    let step = size + 9;
    let fit = c.line_fitter(w, size, face);
    let mut end = y;
    for i in 0..h / step {
        if text.is_empty() {
            break;
        }
        let n = fit(text);
        let line = if i == h / step - 1 && n < text.len() {
            text
        } else {
            &text[..n]
        };
        c.text(
            Rect(x, y + i * step, w, step),
            line.trim_end(),
            size,
            face,
            c.ink,
            false,
        );
        end += step;
        text = &text[n..];
    }
    end
}

impl Tools {
    pub(in crate::progress) fn passage_panel(&self) -> bool {
        self.showing_marks() || self.panel == Some(Panel::Remove)
    }

    pub(in crate::progress) fn paint_passages(
        &self,
        screen: &ReaderScreen<'_>,
        pixels: &mut [u32],
        width: usize,
        paper: u32,
        ink: u32,
    ) -> crate::window::InputSpace {
        use crate::window::InputSpace;
        self.layout.set(None);
        let scale = f32::from(screen.scale_percent()) / 100.;
        if width == 0
            || (width as f32) < 760. * scale
            || ((pixels.len() / width) as f32) < 480. * scale
        {
            return InputSpace::Page;
        }
        let mut c = Canvas::new(pixels, width, scale, paper, ink);
        let l = Layout::new(c.w, c.h, scale);
        self.layout.set(Some(l));
        let Layout {
            left,
            right,
            split,
            h,
            rows,
            ..
        } = l;
        let entries = self.marks.entries();
        if self.panel == Some(Panel::Remove) {
            let Some(index) = self.selected_mark() else {
                return InputSpace::window(pixels, width);
            };
            let entry = &entries[index];
            let (x, y) = (l.w / 2 - 260, l.h / 2 - 122);
            let title = if entry.mark.end.is_some() {
                "Remove highlight?"
            } else {
                "Remove bookmark?"
            };
            c.text(Rect(x, y, 520, 44), title, 31, Face::Serif, ink, false);
            c.label(
                Rect(x, y + 51, 520, 25),
                if entry.note.is_empty() {
                    "Remove this passage from the book."
                } else {
                    "Its saved note will also be removed."
                },
                16,
                c.muted,
            );
            preview(
                &mut c,
                Rect(x, y + 93, 520, 90),
                &entry.mark.excerpt,
                20,
                Face::Serif,
            );
            button(&mut c, l.cancel(), "Cancel", false);
            button(&mut c, l.confirm(), "Remove", true);
            return InputSpace::window(pixels, width);
        }
        let counts = Filter::counts(entries);
        let count = counts[self.filter as usize];
        c.text(
            Rect(left, 15, split - left, 55),
            "Saved passages",
            32,
            Face::Serif,
            ink,
            false,
        );
        button(&mut c, l.close(), "Back to book", false);
        #[cfg(target_os = "macos")]
        if !entries.is_empty() {
            button(&mut c, l.export(), "Export all…", false);
        }
        c.rect(Rect(left, 74, right - left, 1), 0, c.line);
        for (i, filter) in Filter::TABS.into_iter().enumerate() {
            button(
                &mut c,
                l.tab(i),
                &format!("{}  {}", filter.label(), counts[i]),
                self.filter == filter,
            );
        }
        c.label(
            Rect(left + 426, 89, right - left - 426, 39),
            &format!(
                "{} of {} for device exchange",
                self.marks.shared_count(),
                sinopia_device::annotations::MAX_MARKS
            ),
            14,
            c.muted,
        );
        c.rect(Rect(left, 140, right - left, 1), 0, c.line);
        if count == 0 {
            c.text(
                Rect(left, 190, right - left, 50),
                self.marks.error().unwrap_or(self.filter.empty()),
                25,
                Face::Serif,
                ink,
                false,
            );
            c.label(
                Rect(left, 248, right - left, 40),
                "Press B to bookmark a page or select text and press H to highlight.",
                17,
                c.muted,
            );
            return InputSpace::window(pixels, width);
        }
        let page = self.mark_index / rows;
        let mut selected = None;
        for (i, (_, entry)) in self.filter.page(entries, page, rows).enumerate() {
            let rect = l.row(i);
            let Rect(x, y, w, _) = rect;
            let active = i == self.mark_index % rows;
            if active {
                selected = Some(entry);
                c.rect(rect, 7, c.fill);
            }
            c.rect(Rect(x + 2, y + 10, 5, 52), 2, entry.color.rgb());
            c.text(
                Rect(x + 20, y + 6, w - 31, 25),
                &format!(
                    "{}   ·   {}",
                    entry.mark.kind(),
                    entry.mark.chapter_label(screen.reader())
                ),
                14,
                Face::Strong,
                if active { c.accent } else { c.muted },
                false,
            );
            c.text(
                Rect(x + 20, y + 31, w - 31, 33),
                &entry.mark.excerpt,
                19,
                Face::Serif,
                ink,
                false,
            );
        }
        let pages = count.div_ceil(rows);
        if page > 0 {
            button(&mut c, l.previous(), "Previous", false);
        }
        if page + 1 < pages {
            button(&mut c, l.next(), "Next", false);
        }
        c.text(
            Rect(left + 92, h - 58, split - left - 190, 35),
            &format!("Page {} of {}", page + 1, pages),
            14,
            Face::Body,
            c.muted,
            true,
        );
        let Some(entry) = selected else {
            return InputSpace::window(pixels, width);
        };
        let x = split + 24;
        let w = right - x;
        c.rect(Rect(split, 151, 1, h - 174), 0, c.line);
        let scope = if entry.shared {
            "Device exchange"
        } else {
            "Local only"
        };
        c.text(
            Rect(x, 157, w, 28),
            &format!(
                "{}   ·   {}   ·   {scope}",
                entry.mark.kind(),
                entry.color.label()
            ),
            14,
            Face::Strong,
            c.accent,
            false,
        );
        c.text(
            Rect(x, 191, w, 44),
            &entry.mark.chapter_label(screen.reader()),
            27,
            Face::Serif,
            ink,
            false,
        );
        let quote = if entry.quote.is_empty() {
            &entry.mark.excerpt
        } else {
            &entry.quote
        };
        let bottom = h - 112;
        let quote_end = if entry.note.is_empty() {
            bottom
        } else {
            245 + (bottom - 245) / 2
        };
        let end = preview(
            &mut c,
            Rect(x, 245, w, quote_end - 245),
            quote,
            21,
            Face::Serif,
        );
        if !entry.note.is_empty() {
            let quote_end = quote_end.min(end + 24);
            c.text(
                Rect(x, quote_end, w, 27),
                "Note",
                14,
                Face::Strong,
                c.muted,
                false,
            );
            preview(
                &mut c,
                Rect(x, quote_end + 28, w, bottom - quote_end - 28),
                &entry.note,
                16,
                Face::Body,
            );
        }
        if let Some(msg) = self.message {
            c.label(Rect(x, h - 109, w, 26), msg, 14, ink);
        }
        c.rect(Rect(x, h - 80, w, 1), 0, c.line);
        button(
            &mut c,
            l.edit(),
            if entry.note.is_empty() {
                "Add note"
            } else {
                "Edit note"
            },
            false,
        );
        button(&mut c, l.remove(), "Remove…", false);
        button(&mut c, l.open(), "Go to passage", true);
        InputSpace::window(pixels, width)
    }
}

impl<S: super::super::DesktopStore<Error: Display>, F: EventSink> ReadingView<'_, S, F> {
    pub(super) fn passage_tap(&mut self, l: Layout, frame: &Frame, x: u16, y: u16) -> Change {
        let hit = |r: Rect| r.contains((x as f32 / l.scale) as i32, (y as f32 / l.scale) as i32);
        if self.tools.panel == Some(Panel::Remove) {
            return if hit(l.cancel()) {
                self.tool_command(Command::Back, frame)
            } else if hit(l.confirm()) {
                self.tool_command(Command::Select, frame)
            } else {
                Change::None
            };
        }
        if hit(l.close()) {
            return self.close_tools();
        }
        #[cfg(target_os = "macos")]
        if hit(l.export()) && !self.tools.marks.entries().is_empty() {
            self.tools.export_requested = true;
            return Change::Redraw;
        }
        for (i, filter) in Filter::TABS.into_iter().enumerate() {
            if hit(l.tab(i)) {
                return self.reader_action(Action::PassageFilter(filter), frame);
            }
        }
        let count = self.tools.count();
        if count == 0 {
            return Change::None;
        }
        let page = self.tools.index() / l.rows;
        if hit(l.edit()) {
            return self.edit_note();
        }
        if hit(l.remove()) {
            return self.reader_action(Action::Remove, frame);
        }
        if hit(l.open()) {
            return self.tool_command(Command::Select, frame);
        }
        let index = if hit(l.previous()) && page > 0 {
            (page - 1) * l.rows
        } else if hit(l.next()) && (page + 1) * l.rows < count {
            (page + 1) * l.rows
        } else if let Some(i) = (0..l.rows).find(|&i| hit(l.row(i))) {
            page * l.rows + i
        } else {
            return Change::None;
        };
        if index >= count {
            return Change::None;
        }
        self.tools.focus(index);
        self.tools.message = None;
        Change::Redraw
    }
}
