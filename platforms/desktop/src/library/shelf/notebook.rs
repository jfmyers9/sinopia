//! An independent, read-only library view. The only transition that opens
//! a book (and thus changes reading state) is an explicit Open passage.
mod paint;
mod scan;
use super::{
    Browser, Catalog, Change, Command, Frame, Gesture, Hit, Input, Opened, Rect, Result, Search,
};
use crate::notebook::Entry;
use scan::{Scan, Snapshot, Volume};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};
#[cfg(any(target_os = "macos", test))]
use std::{
    fs::File,
    io::{self, Write},
};
use winit::keyboard::{Key, NamedKey};

type Row = (usize, usize);

#[derive(Default)]
pub(in crate::library) struct Panel {
    scan: Option<Scan>,
    data: Snapshot,
    matches: Vec<Row>,
    cursor: Row,
    query: String,
    pub search: Search,
    selected: usize,
    detail: usize,
    #[cfg(target_os = "macos")]
    pub export: bool,
    error: Option<&'static str>,
    layout: RefCell<Layout>,
}

#[derive(Default)]
struct Layout {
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
        normalized.extend(word.chars().flat_map(char::to_lowercase));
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
            scan: root.map(Scan::new),
            ..Self::default()
        }
    }
    pub fn pending(&self) -> bool {
        self.scan.as_ref().is_some_and(Scan::pending)
    }
    fn searching(&self) -> bool {
        self.scan.is_some() || self.cursor.0 < self.data.books.len()
    }
    pub fn advance(&mut self, catalog: &mut Catalog) -> bool {
        if let Some(scan) = &mut self.scan {
            if catalog.advance() {
                return true;
            }
            match scan.advance(catalog) {
                Ok(None) => return !scan.pending(),
                Ok(Some(data)) => {
                    let count = data.books.iter().map(|b| b.entries.len()).sum();
                    if self.matches.try_reserve_exact(count).is_err() {
                        self.error = Some("Not enough memory");
                    } else {
                        self.data = data;
                    }
                }
                Err(err) => {
                    eprintln!("sinopia: {err}");
                    self.error = Some("Could not load notebook");
                }
            }
            self.scan = None;
        } else if !self.searching() {
            return false;
        }
        // Each tick examines at most 64 records or 256 KiB plus a final
        // record. An edit restarts on the in-memory snapshot, without I/O.
        let mut bytes = 0;
        for _ in 0..64 {
            let (b, i) = self.cursor;
            let Some(book) = self.data.books.get(b) else {
                break;
            };
            let entry = &book.entries[i];
            if self.query.is_empty()
                || [
                    book.title.as_str(),
                    excerpt(entry),
                    &entry.note,
                    entry.color.label(),
                    &location(entry),
                ]
                .iter()
                .any(|field| normalized(field).contains(&self.query))
            {
                self.matches.push(self.cursor);
            }
            self.cursor = if i + 1 == book.entries.len() {
                (b + 1, 0)
            } else {
                (b, i + 1)
            };
            bytes += book.title.len() + entry.note.len() + excerpt(entry).len();
            if bytes >= 256 << 10 {
                break;
            }
        }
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
        if let Some(msg) = self.error {
            return msg.into();
        }
        if self.scan.is_some() {
            return "Loading notebook…".into();
        }
        if self.searching() {
            return "Searching…".into();
        }
        let mut label = if self.matches.is_empty() {
            if self.query.is_empty() {
                "No saved passages".into()
            } else {
                "No matches".into()
            }
        } else {
            format!("{} of {}", self.selected + 1, self.matches.len())
        };
        if self.data.skipped > 0 {
            label.push_str(&format!("  ·  {} unreadable", self.data.skipped));
        }
        label
    }
    fn row(&self, index: usize) -> Option<(&Volume, &Entry)> {
        let &(b, i) = self.matches.get(index)?;
        let book = &self.data.books[b];
        Some((book, &book.entries[i]))
    }
    #[cfg(any(target_os = "macos", test))]
    pub fn write(&self, file: &mut File) -> io::Result<usize> {
        if self.searching() {
            return Err(io::Error::other("Wait for the notebook search to finish."));
        }
        if self.matches.is_empty() {
            return Err(io::Error::other("No passages to export."));
        }
        writeln!(file, "# Sinopia Notebook\n")?;
        for &(b, i) in &self.matches {
            let book = &self.data.books[b];
            crate::notebook_export::write_entry(file, &book.title, book.id, &book.entries[i])?;
        }
        Ok(self.matches.len())
    }
    pub fn key(&mut self, key: &Key) -> Option<Command> {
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
                self.query = normalized(self.search.query());
                self.matches.clear();
                self.cursor = (0, 0);
                self.reset(0);
            }
            _ => (),
        }
        None
    }
    fn reset(&mut self, index: usize) {
        self.selected = index;
        self.detail = 0;
        self.layout.get_mut().pages.clear();
        self.layout.get_mut().next = None;
        if !self.data.books.is_empty() {
            self.error = None;
        }
    }
}

impl<'a, F: FnMut(&Path, &Frame, u16) -> Result<Opened<'a>>> Browser<'a, F> {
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
            Some(Hit::Item(i)) if i < panel.matches.len() => panel.reset(i),
            Some(Hit::Info(0)) => return self.notebook_command(Command::Left, frame),
            Some(Hit::Info(1)) => return self.notebook_command(Command::Right, frame),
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
                if let Ok((actual, view)) = (self.open)(&path, frame, self.scale_percent)
                    && actual == id
                {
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
                        (panel.selected + step).min(panel.matches.len().saturating_sub(1))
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
