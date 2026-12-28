//! An independent, read-only library view. The only transition that opens
//! a book (and thus changes reading state) is an explicit Open passage.
#[cfg(target_os = "macos")]
mod accessibility;
#[cfg(any(target_os = "macos", test))]
mod export;
mod paint;
mod results;
mod scan;
use super::{
    Browser, Catalog, Change, Command, Frame, Gesture, Hit, Input, Opened, Rect, Result, Search,
};
use crate::notebook::Entry;
use results::{Snapshot, Volume};
use scan::Scan;
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};
#[cfg(any(target_os = "macos", test))]
use std::{fs::File, io};
use winit::keyboard::{Key, NamedKey};

#[derive(Default)]
pub(in crate::library) struct Panel {
    scan: Option<Scan>,
    data: Snapshot,
    root: Option<PathBuf>,
    query: String,
    pub search: Search,
    selected: usize,
    detail: usize,
    #[cfg(target_os = "macos")]
    pub export: bool,
    #[cfg(any(target_os = "macos", test))]
    job: Option<export::Job>,
    #[cfg(any(target_os = "macos", test))]
    notice: Option<String>,
    error: Option<&'static str>,
    layout: RefCell<Layout>,
}

#[derive(Default)]
struct Layout {
    #[cfg(target_os = "macos")]
    scale: f32,
    #[cfg(target_os = "macos")]
    detail_end: usize,
    hits: Vec<(Rect, Hit)>,
    pages: Vec<usize>,
    next: Option<usize>,
    rows: usize,
}

fn excerpt(e: &Entry) -> &str {
    if e.quote.is_empty() {
        &e.mark.excerpt
    } else {
        &e.quote
    }
}

fn normalized(text: &str) -> String {
    let mut normalized = String::new();
    for word in text.split_whitespace() {
        if !normalized.is_empty() {
            normalized.push(' ');
        }
        if word.is_ascii() {
            let start = normalized.len();
            normalized.push_str(word);
            normalized[start..].make_ascii_lowercase();
        } else {
            normalized.extend(word.chars().flat_map(char::to_lowercase));
        }
    }
    normalized
}

fn location(e: &Entry) -> String {
    let pos = e.mark.start;
    let mut location = String::new();
    if let Some(c) = pos.chapter {
        location = format!("Chapter {}  ·  ", u64::from(c) + 1);
    }
    location.push_str(&format!("Byte {}", pos.byte_offset));
    if let Some(end) = e.mark.end {
        location.push_str(&format!("–{end}"));
    }
    location
}

impl Panel {
    fn new(root: Option<PathBuf>) -> Self {
        Self {
            error: root.is_none().then_some("Local storage unavailable"),
            scan: root.clone().map(Scan::new),
            root,
            ..Self::default()
        }
    }
    pub fn pending(&self) -> bool {
        #[cfg(any(target_os = "macos", test))]
        if self.exporting() {
            return true;
        }
        self.scan.as_ref().is_some_and(Scan::pending)
    }
    fn searching(&self) -> bool {
        self.scan.is_some()
    }
    pub fn advance(&mut self, catalog: &mut Catalog) -> bool {
        #[cfg(any(target_os = "macos", test))]
        if self.exporting() {
            return self.poll_export();
        }
        let Some(scan) = &mut self.scan else {
            return false;
        };
        if catalog.advance() {
            return true;
        }
        match scan.advance(catalog, &self.query) {
            Ok(None) => return !scan.pending(),
            Ok(Some(data)) => self.data = data,
            Err(message) => self.error = Some(message),
        }
        self.scan = None;
        true
    }
    pub fn title(&self) -> String {
        if self.search.focused() {
            format!("Notebook   ·   {}   ·   Enter to open", self.search.field())
        } else {
            format!(
                "Notebook   ·   {}   ·   / search   ·   ↑ ↓ select   ·   ← → read   ·   Enter open",
                self.status()
            )
        }
    }
    fn status(&self) -> String {
        #[cfg(any(target_os = "macos", test))]
        if let Some(text) = &self.notice {
            return text.clone();
        }
        if let Some(msg) = self.error {
            return msg.into();
        }
        if self.searching() && self.query.is_empty() {
            return "Loading notebook…".into();
        }
        if self.searching() {
            return "Searching…".into();
        }
        let mut label = if self.data.len == 0 {
            if self.query.is_empty() {
                "No saved passages".into()
            } else {
                "No matches".into()
            }
        } else {
            format!("{} of {}", self.selected + 1, self.data.len)
        };
        if self.data.skipped > 0 {
            label.push_str(&format!("  ·  {} unreadable", self.data.skipped));
        }
        if self.data.previews > 0 {
            label.push_str(&format!("  ·  {} preview only", self.data.previews));
        }
        label
    }
    fn row(&self, index: usize) -> Option<(&Volume, &Entry)> {
        self.data.row(index)
    }
    #[cfg(any(target_os = "macos", test))]
    pub fn write(&self, file: &mut File) -> io::Result<usize> {
        if self.searching() {
            return Err(io::Error::other("Wait for the notebook search to finish."));
        }
        if self.data.len == 0 {
            return Err(io::Error::other("No passages to export."));
        }
        self.data.rows().write(file, |_| Ok(()))
    }
    pub fn key(&mut self, key: &Key) -> Option<Command> {
        #[cfg(any(target_os = "macos", test))]
        if self.exporting() && *key == Key::Named(NamedKey::Escape) {
            return Some(Command::Back);
        }
        match key {
            Key::Named(NamedKey::Enter) => return Some(Command::Select),
            Key::Named(NamedKey::Escape | NamedKey::Tab) => self.search.finish(),
            Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                self.search.finish();
                return Some(if *key == Key::Named(NamedKey::ArrowUp) {
                    Command::Up
                } else {
                    Command::Down
                });
            }
            _ if self.search.edit(key) => {
                #[cfg(any(target_os = "macos", test))]
                {
                    // A new search supersedes any export of the previous result.
                    self.job = None;
                    self.notice = None;
                }
                self.query = normalized(self.search.query());
                self.data = Snapshot::default();
                if let Some(scan) = &self.scan {
                    if scan.pending() {
                        scan.cancel();
                    }
                } else if let Some(root) = &self.root {
                    self.scan = Some(Scan::new(root.clone()));
                    self.error = None;
                }
                self.reset(0);
            }
            _ => (),
        }
        None
    }
    fn reset(&mut self, index: usize) {
        #[cfg(any(target_os = "macos", test))]
        if !self.exporting() {
            self.notice = None;
        }
        self.selected = index;
        self.detail = 0;
        let layout = self.layout.get_mut();
        layout.pages.clear();
        layout.next = None;
        #[cfg(target_os = "macos")]
        {
            layout.detail_end = 0;
        }
        if self.data.len > 0 {
            self.error = self.data.focus(index).err();
        }
    }
}

impl<'a, F: FnMut(&Path, &Frame, u16, Option<sinopia_core::BookId>) -> Result<Opened<'a>>>
    Browser<'a, F>
{
    pub(in crate::library) fn show_notebook(&mut self) -> Change {
        self.shelf.cache.stop();
        self.catalog.search.finish();
        #[cfg(not(test))]
        let root = crate::progress::progress_dirs().map(|dirs| dirs.0);
        #[cfg(test)]
        let root = self.shelf.cache.progress.clone();
        self.notebook = Some(Box::new(Panel::new(root)));
        Change::Opened
    }
    pub(in crate::library) fn notebook_touch(&mut self, gesture: Gesture, frame: &Frame) -> Change {
        let Some(panel) = &mut self.notebook else {
            return Change::None;
        };
        let hit = match gesture {
            Gesture::Tap(x, y) if self.shelf.enabled => {
                let scale = self.shelf.scale;
                panel
                    .layout
                    .borrow()
                    .hits
                    .iter()
                    .rev()
                    .find(|(r, _)| r.contains((x as f32 / scale) as i32, (y as f32 / scale) as i32))
                    .map(|(_, hit)| *hit)
            }
            Gesture::Tap(x, y) => panel.fixed_hit(frame, x, y),
            Gesture::Swipe(dir) => {
                return self.notebook_command(
                    Command::Turn(match dir {
                        super::Direction::Up | super::Direction::Left => Input::Next,
                        _ => Input::Previous,
                    }),
                    frame,
                );
            }
            _ => None,
        };
        panel.search.finish();
        match hit {
            Some(Hit::Search) => panel.search.focus(),
            Some(Hit::Clear) => {
                panel.search.focus();
                panel.key(&Key::Named(NamedKey::Clear));
            }
            Some(Hit::Back) => return self.notebook_command(Command::Back, frame),
            Some(Hit::Open(_)) => return self.notebook_command(Command::Select, frame),
            Some(Hit::Page(i)) => {
                return self.notebook_command(
                    if i == Input::Previous {
                        Command::Up
                    } else {
                        Command::Down
                    },
                    frame,
                );
            }
            Some(Hit::Item(i)) if i < panel.data.len => panel.reset(i),
            Some(Hit::Info(0)) => return self.notebook_command(Command::Left, frame),
            Some(Hit::Info(1)) => return self.notebook_command(Command::Right, frame),
            #[cfg(target_os = "macos")]
            Some(Hit::Options) if panel.exporting() => panel.stop_export(),
            #[cfg(target_os = "macos")]
            Some(Hit::Options) => panel.export = true,
            #[cfg(target_os = "macos")]
            Some(Hit::Manage(0)) => sinopia_appkit::review::request_recovery(),
            _ => (),
        }
        Change::Redraw
    }
    pub(in crate::library) fn notebook_command(
        &mut self,
        command: Command,
        frame: &Frame,
    ) -> Change {
        let Some(panel) = &mut self.notebook else {
            return Change::None;
        };
        panel.search.finish();
        let page = panel.layout.get_mut().rows.max(1);
        match command {
            #[cfg(any(target_os = "macos", test))]
            Command::Back if panel.exporting() => panel.stop_export(),
            Command::Back => {
                self.notebook = None;
                return Change::Closed;
            }
            Command::Select => {
                let Some((book, entry)) = panel.row(panel.selected) else {
                    return Change::Redraw;
                };
                let Some(path) = &book.path else {
                    panel.error = Some("Book unavailable in this library");
                    return Change::Redraw;
                };
                let (path, id, title, start) =
                    (path.clone(), book.id, book.title.clone(), entry.mark.start);
                if let Some((path, view)) = super::super::open_copy(
                    &mut self.open,
                    &self.catalog,
                    &path,
                    id,
                    frame,
                    self.scale_percent,
                ) {
                    self.notebook = None;
                    self.catalog.opened(&path, id);
                    self.begin_reader(path, title, id, view);
                    if let Some(view) = &mut self.reader {
                        view.notebook_jump(id, start);
                    }
                } else {
                    panel.error = Some("Book unavailable or changed");
                }
            }
            Command::Up | Command::Down | Command::Turn(_) => {
                let step = if matches!(command, Command::Turn(_)) {
                    page
                } else {
                    1
                };
                panel.reset(
                    if matches!(command, Command::Up | Command::Turn(Input::Previous)) {
                        panel.selected.saturating_sub(step)
                    } else {
                        (panel.selected + step).min(panel.data.len.saturating_sub(1))
                    },
                );
            }
            Command::Left => {
                if let Some(page) = panel.layout.get_mut().pages.pop() {
                    panel.detail = page;
                }
            }
            Command::Right => {
                if let Some(next) = panel.layout.get_mut().next.take() {
                    panel.layout.get_mut().pages.push(panel.detail);
                    panel.detail = next;
                }
            }
            Command::Menu => return Change::None,
        }
        Change::Redraw
    }
}

#[cfg(test)]
mod tests;
