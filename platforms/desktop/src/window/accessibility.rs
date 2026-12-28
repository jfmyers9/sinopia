//! Mirror only the last painted page. Accessibility queries must never open
//! books, paginate another chapter, or change reading progress.
use super::{Change, Command, Input, ReaderAction, Shortcut, WindowView};
use sinopia_appkit::accessibility::Role;
use winit::keyboard::{Key, NamedKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Command(Command),
    Key(NamedKey),
    Reader(ReaderAction),
    Choose(isize),
    Search,
    Dictionary,
    Notebook,
    Export,
    Tap(u16, u16),
}

impl Action {
    fn invoke(self, view: &mut dyn WindowView, frame: &Frame) -> Change {
        match self {
            Self::Command(cmd) => view.command(cmd, frame),
            Self::Key(key) => view.search_key(&Key::Named(key), frame),
            Self::Reader(key) => view.shortcut(Shortcut::Reader(key), frame),
            Self::Dictionary => view.shortcut(Shortcut::Dictionary, frame),
            Self::Notebook => view.shortcut(Shortcut::Notebook, frame),
            Self::Search => view.shortcut(Shortcut::Search, frame),
            Self::Choose(delta) => {
                let step = if delta < 0 {
                    Command::Up
                } else {
                    Command::Down
                };
                for _ in 0..delta.unsigned_abs() {
                    let change = view.command(step, frame);
                    if change != Change::Redraw {
                        return change;
                    }
                }
                view.command(Command::Select, frame)
            }
            Self::Tap(x, y) => view.touch(sinopia_core::touch::Gesture::Tap(x, y), frame),
            Self::Export => Change::None, // The window owns the save panel.
        }
    }
}
use sinopia_core::{BookId, Frame, View, controls::ReaderScreen};
use std::path::PathBuf;

#[derive(Default, PartialEq, Debug)]
pub(crate) struct Page {
    pub context: &'static str,
    pub heading: String,
    pub items: Vec<String>,
    pub selected: usize,
    pub roles: Vec<Role>,
    pub actions: Vec<Option<Action>>,
    pub anchor: Option<(BookId, sinopia_core::ReadingPosition)>,
    pub frames: Vec<[f64; 4]>,
    // Equal titles can represent entirely different files after a rescan.
    pub books: Vec<(PathBuf, Option<BookId>)>,
}

pub(crate) fn label(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(256).collect()
}

impl Page {
    pub fn overlay(context: &'static str, heading: impl Into<String>) -> Self {
        Self {
            context,
            heading: heading.into(),
            selected: usize::MAX,
            ..Default::default()
        }
    }

    fn add(&mut self, text: String, role: Role, action: Option<Action>) {
        self.items.push(text);
        self.roles.push(role);
        self.actions.push(action);
    }

    pub fn text(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !text.trim().is_empty() {
            self.add(text, Role::Text, None);
        }
    }

    pub fn button(&mut self, text: impl Into<String>, action: Action) {
        self.add(text.into(), Role::Button, Some(action));
    }

    pub fn field(&mut self, title: &str, role: Role, action: Option<Action>, focused: bool) {
        if focused {
            self.selected = self.items.len();
        }
        self.add(title.into(), role, action);
    }

    pub fn command(&mut self, name: &str, command: Command) {
        self.button(name, Action::Command(command));
    }

    pub fn choice(&mut self, name: impl Into<String>, index: usize, focus: usize) {
        if index == focus {
            self.selected = self.items.len();
        }
        self.button(name, Action::Choose(index as isize - focus as isize));
    }

    pub fn close(&mut self) {
        self.command("Close", Command::Back);
    }

    pub fn adjustments(&mut self, label: String, adjustable: bool) {
        self.heading.push_str(&format!(", {label}"));
        self.command("Previous setting", Command::Up);
        self.command("Next setting", Command::Down);
        if adjustable {
            self.command("Decrease or previous value", Command::Left);
            self.command("Increase or next value", Command::Right);
        }
        self.command(if adjustable { "Apply" } else { &label }, Command::Select);
        self.command("Cancel", Command::Back);
    }

    pub fn pages(&mut self) {
        self.command("Previous page", Command::Left);
        self.command("Next page", Command::Right);
    }

    pub fn export(&self, view: &dyn WindowView, frame: &Frame, value: &str) -> bool {
        value
            .parse::<usize>()
            .ok()
            .and_then(|i| self.actions.get(i))
            == Some(&Some(Action::Export))
            && view.notebook_open()
            && *self == view.accessible_page(frame)
    }

    pub(crate) fn reader(screen: &ReaderScreen<'_>, frame: &Frame, source: Option<&str>) -> Self {
        let reader = screen.reader();
        let mut heading = label(reader.title().or(source).unwrap_or("Book"));
        if let Some(chapter) = reader.chapter_title().filter(|s| !s.is_empty()) {
            heading.push_str(", ");
            heading.push_str(&label(chapter));
        }
        if let Some(chapter) = reader.chapter_index() {
            heading.push_str(&format!(
                ", chapter {} of {}, chapter page {}",
                chapter + 1,
                reader.chapter_count(),
                reader.progress().page
            ));
        } else {
            heading.push_str(&format!(", page {}", reader.progress().page));
        }
        let mut page = Self {
            context: "reader",
            anchor: Some((reader.book_id(), screen.anchor())),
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
            "ax-open" | "ax-focus" => {
                let Some(i) = value.parse::<usize>().ok() else {
                    return Change::None;
                };
                let allowed = match self.roles.get(i) {
                    Some(Role::Button) => action == "ax-open",
                    Some(Role::Field { .. } | Role::Input { .. }) => action == "ax-focus",
                    _ => false,
                };
                if allowed && let Some(Some(target)) = self.actions.get(i) {
                    return target.invoke(view, frame);
                }
                Change::None
            }
            "ax-set-selection" | "ax-replace" => {
                let Some((index, data)) = value.split_once(':') else {
                    return Change::None;
                };
                let Some(Role::Field { value, .. }) = index
                    .parse::<usize>()
                    .ok()
                    .filter(|i| *i == self.selected)
                    .and_then(|i| self.roles.get(i))
                else {
                    return Change::None;
                };
                let edit = if action == "ax-replace" {
                    if !data.is_empty() {
                        return view.paste_text(data, frame);
                    }
                    super::NoteEdit::DeleteSelection
                } else {
                    let Some((start, end)) = data.split_once(':').and_then(|(a, b)| {
                        Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?))
                    }) else {
                        return Change::None;
                    };
                    if start > end || !value.is_char_boundary(start) || !value.is_char_boundary(end)
                    {
                        return Change::None;
                    }
                    super::NoteEdit::SelectRange(start, end)
                };
                view.shortcut(Shortcut::Reader(ReaderAction::EditNote(edit)), frame)
            }
            "ax-next" | "ax-previous" if matches!(self.context, "reader" | "shelf") => {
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
        sinopia_appkit::accessibility::update(
            next.context,
            &next.heading,
            &next.items,
            next.selected,
            &frames,
            &next.roles,
        );
        self.page = next;
        self.geometry = geometry;
    }
}
