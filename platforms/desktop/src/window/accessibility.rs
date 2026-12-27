//! Mirror only the last painted page. Accessibility queries must never open
//! books, paginate another chapter, or change reading progress.
use super::{Change, Command, Input, WindowView};
use sinopia_core::{BookId, Frame, View, controls::ReaderScreen};
use std::path::PathBuf;

#[derive(Default, PartialEq, Debug)]
pub(crate) struct Page {
    pub context: &'static str,
    pub heading: String,
    pub items: Vec<String>,
    pub selected: usize,
    pub frames: Vec<[f64; 4]>,
    // Equal titles can represent entirely different files after a rescan.
    pub books: Vec<(PathBuf, Option<BookId>)>,
}

pub(crate) fn label(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(256).collect()
}

impl Page {
    pub(crate) fn reader(screen: &ReaderScreen<'_>, frame: &Frame, source: Option<&str>) -> Self {
        let reader = screen.reader();
        let mut heading = label(reader.title().or(source).unwrap_or("Book"));
        if let Some(chapter) = reader.chapter_title().filter(|s| !s.is_empty()) {
            heading.push_str(", ");
            heading.push_str(&label(chapter));
        }
        heading.push_str(&format!(", page {}", reader.progress().page));
        let mut page = Self {
            context: "reader",
            heading,
            selected: usize::MAX,
            ..Self::default()
        };
        let offset = screen
            .anchor()
            .byte_offset
            .saturating_sub(reader.position().byte_offset);
        let (width, height) = (frame.width() as f64, frame.height() as f64);
        let mut start = 0;
        let text = reader.page_text();
        let visible = &text[..text.floor_char_boundary((1 << 20) - 4096)];
        for paragraph in visible.split_inclusive('\n') {
            let end = start + paragraph.len();
            let body = paragraph.trim();
            if !body.is_empty() {
                if page.selected == usize::MAX && offset < end as u64 {
                    page.selected = page.items.len();
                }
                let (mut left, mut top, mut right, mut bottom) =
                    (frame.width(), frame.height(), 0, 0);
                reader.highlight_rects(start..end, |x, y| {
                    left = left.min(x.start);
                    top = top.min(y.start);
                    right = right.max(x.end);
                    bottom = bottom.max(y.end);
                });
                page.items.push(body.replace('\0', " "));
                page.frames.push([
                    left as f64 / width,
                    top as f64 / height,
                    right.saturating_sub(left) as f64 / width,
                    bottom.saturating_sub(top) as f64 / height,
                ]);
                if page.items.len() == 1024 {
                    break;
                }
            }
            start = end;
        }
        // A graphic-only chapter has no paragraph to expose. Describe
        // its visible images without putting labels into the book text.
        if page.items.is_empty() {
            for image in reader.figures() {
                let (x, y, w, h) = image.bounds;
                page.items.push(label(image.label()));
                page.frames.push([
                    x as f64 / width,
                    y as f64 / height,
                    w as f64 / width,
                    h as f64 / height,
                ]);
            }
            page.selected = if page.items.is_empty() { usize::MAX } else { 0 };
        }
        if !page.items.is_empty() {
            page.selected = page.selected.min(page.items.len() - 1);
        }
        page
    }

    pub(crate) fn action(
        &self,
        view: &mut dyn WindowView,
        frame: &Frame,
        action: &str,
        value: &str,
    ) -> Change {
        if self.context.is_empty() || *self != view.accessible_page(frame) {
            return Change::None;
        }
        match action {
            "ax-open" if self.context == "shelf" => {
                if let Ok(index) = value.parse::<usize>()
                    && index < self.books.len()
                {
                    return view.accessible_open(index, frame);
                }
                Change::None
            }
            "ax-next" | "ax-previous" => {
                let next = action == "ax-next";
                let command = if self.context == "shelf" {
                    if next { Command::Right } else { Command::Left }
                } else {
                    Command::Turn(if next { Input::Next } else { Input::Previous })
                };
                view.command(command, frame)
            }
            _ => Change::None,
        }
    }
}

#[derive(Default)]
pub(super) struct Presentation {
    pub page: Page,
    geometry: (usize, usize, usize, bool),
}

impl Presentation {
    // The native page spans the content width. Rust centers narrower reading
    // columns inside it. Keep local coordinates for stale action checks.
    pub(super) fn present(
        &mut self,
        next: Page,
        viewport: super::Viewport,
        width: usize,
        footer: bool,
    ) {
        let geometry = (viewport.left, viewport.w, width, footer);
        if width == 0 || (self.page == next && self.geometry == geometry) {
            return;
        }
        let mut frames = next.frames.clone();
        if next.context == "reader" {
            for rect in &mut frames {
                rect[0] = (viewport.left as f64 + rect[0] * viewport.w as f64) / width as f64;
                rect[2] *= viewport.w as f64 / width as f64;
            }
        }
        sinopia_appkit::accessibility::update_with_frames(
            next.context,
            &next.heading,
            &next.items,
            next.selected,
            &frames,
        );
        self.page = next;
        self.geometry = geometry;
    }
}
