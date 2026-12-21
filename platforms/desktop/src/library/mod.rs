//! Directory mode keeps the catalog alive while the existing desktop reader
//! owns input. Both views share the window, frame and event loop.
mod catalog;
mod marks;
mod overview;
pub mod reader;
mod recent;
mod render;
mod search;
mod state;

use self::{catalog::Catalog, marks::Mark, overview::AllBooks};
use crate::{
    Result,
    progress::statistics::Statistics,
    window::{Shortcut, WindowView},
};
use sinopia_core::{
    BookId, Frame, Input, View,
    controls::{Cause, Change, Command},
};
use std::path::{Path, PathBuf};
use winit::keyboard::{Key, NamedKey};

pub type Opened<'a> = (BookId, Box<dyn WindowView + 'a>);

pub struct Browser<'a, F> {
    catalog: Catalog,
    statistics: Statistics,
    overview: Option<AllBooks>,
    reader: Option<Box<dyn WindowView + 'a>>,
    open: F,
}

impl<'a, F: FnMut(&Path, &Frame) -> Result<Opened<'a>>> Browser<'a, F> {
    pub fn new(root: PathBuf, open: F) -> Self {
        Self::with_state(root, state::directory(), Statistics::local(), open)
    }

    pub(crate) fn with_state(
        root: PathBuf,
        state: Option<PathBuf>,
        statistics: Statistics,
        open: F,
    ) -> Self {
        Self {
            catalog: Catalog::new(root, state),
            statistics,
            overview: None,
            reader: None,
            open,
        }
    }

    fn select(&mut self, frame: &Frame) {
        let Some(book) = self.catalog.selected() else {
            if !self.catalog.favourites_only
                && !self.catalog.finished_only
                && self.catalog.search.query().is_empty()
            {
                self.catalog.rescan();
            }
            return;
        };
        // A stale path or damaged chapter in one copy needn't prevent
        // reading another. Re-check the key before accepting a replacement.
        for path in &book.locations {
            match (self.open)(path, frame) {
                Ok((id, mut view)) if book.id.is_none_or(|expected| expected == id) => {
                    let path = path.clone();
                    self.catalog.opened(&path, id);
                    view.lifecycle(Cause::Open);
                    self.reader = Some(view);
                    return;
                }
                Ok(_) => eprintln!("sinopia: {} changed since scan", path.display()),
                Err(error) => eprintln!("sinopia: cannot open {}: {error}", path.display()),
            }
        }
        self.catalog.message = Some("Cannot open. R to rescan".into());
    }
}

impl<'a, F: FnMut(&Path, &Frame) -> Result<Opened<'a>>> WindowView for Browser<'a, F> {
    fn content(&self) -> &dyn View {
        match &self.reader {
            Some(view) => view.content(),
            None => &self.catalog,
        }
    }

    fn draw(&self, frame: &mut Frame) {
        if let Some(view) = &self.reader {
            view.draw(frame);
        } else if let Some(overview) = &self.overview {
            overview.draw(frame);
        } else {
            self.catalog.render(frame);
        }
    }

    fn library_title(&self) -> Option<String> {
        (self.reader.is_none() && self.overview.is_none()).then(|| {
            let search = &self.catalog.search;
            if search.focused() {
                return format!(
                    "Search “{}”  •  Enter results  •  Ctrl+U clear  •  Esc cancel",
                    search.query()
                );
            }
            let name = self.catalog.selected().map_or("Library", |b| &b.title);
            format!("↑ ↓ select  •  ← → page  •  Enter open  •  S statistics  •  Tab sort  •  R rescan  •  {name}")
        })
    }

    fn advance(&mut self) -> bool {
        // Hold the folder cursor and its current selection for the entire modal.
        if let Some(overview) = &mut self.overview {
            return overview.advance();
        }
        self.reader.is_none() && self.catalog.advance()
    }

    fn toggle_statistics(&mut self) -> Change {
        if let Some(view) = &mut self.reader {
            return view.toggle_statistics();
        }
        if self.search_focused() {
            return Change::None;
        }
        if self.overview.take().is_some() {
            return Change::Closed;
        }
        self.overview = Some(AllBooks::open(self.statistics.overview()));
        Change::Opened
    }

    fn statistics_title(&self) -> Option<String> {
        if let Some(overview) = &self.overview {
            return Some(overview.title());
        }
        self.reader.as_ref()?.statistics_title()
    }

    fn dictionary_title(&self) -> Option<String> {
        self.reader.as_ref()?.dictionary_title()
    }

    fn menu_open(&self) -> bool {
        self.overview.is_some() || self.reader.as_ref().is_some_and(|view| view.menu_open())
    }

    fn lifecycle(&mut self, cause: Cause) {
        if let Some(view) = &mut self.reader {
            view.lifecycle(cause);
        }
    }

    fn search_focused(&self) -> bool {
        self.reader.is_none() && self.catalog.search.focused()
    }

    fn search_key(&mut self, key: &Key, frame: &Frame) -> Change {
        match key {
            Key::Named(NamedKey::Escape) => return self.command(Command::Back, frame),
            Key::Named(NamedKey::Enter | NamedKey::Tab) => {
                return self.command(Command::Select, frame);
            }
            _ => {
                if self.catalog.search.edit(key) {
                    self.catalog.refilter();
                }
            }
        }
        Change::Redraw
    }

    fn shortcut(&mut self, key: Shortcut, frame: &Frame) -> Change {
        if let Some(view) = &mut self.reader {
            return match key {
                Shortcut::Statistics | Shortcut::Dictionary => view.shortcut(key, frame),
                _ => Change::None,
            };
        }
        match key {
            Shortcut::Statistics => return self.toggle_statistics(),
            _ if self.overview.is_some() => return Change::None,
            Shortcut::Search => self.catalog.search.focus(),
            Shortcut::Favourite => self.catalog.toggle_mark(Mark::Favourite, frame),
            Shortcut::Finished => self.catalog.toggle_mark(Mark::Finished, frame),
            Shortcut::Filter => self.catalog.toggle_filter(Mark::Favourite),
            Shortcut::FinishedFilter => self.catalog.toggle_filter(Mark::Finished),
            Shortcut::Order => self.catalog.cycle(),
            Shortcut::Rescan => self.catalog.rescan(),
            Shortcut::Dictionary => return Change::None,
        }
        Change::Redraw
    }

    fn command(&mut self, command: Command, frame: &Frame) -> Change {
        if self.overview.is_some() {
            return match command {
                Command::Back | Command::Select => self.toggle_statistics(),
                _ => Change::None,
            };
        }
        if let Some(view) = &mut self.reader {
            let change = view.command(command, frame);
            if change != Change::Exit {
                return change;
            }
            view.lifecycle(Cause::Close);
            self.reader = None;
            return Change::Redraw;
        }
        if command == Command::Back
            && (self.search_focused() || !self.catalog.search.query().is_empty())
        {
            self.catalog.search = Default::default();
            self.catalog.refilter();
            return Change::Redraw;
        }
        if self.search_focused() {
            if command == Command::Select {
                self.catalog.search.finish();
                return Change::Redraw;
            }
            return Change::None;
        }
        match command {
            Command::Back => return Change::Exit,
            Command::Select => self.select(frame),
            Command::Menu => self.catalog.cycle(),
            Command::Up => {
                self.catalog.step(Input::Previous);
            }
            Command::Down => {
                self.catalog.step(Input::Next);
            }
            Command::Left => {
                self.catalog.turn_page(Input::Previous);
            }
            Command::Right => {
                self.catalog.turn_page(Input::Next);
            }
            Command::Turn(input) => {
                self.catalog.handle(input);
            }
        }
        Change::Redraw
    }
}

#[cfg(test)]
mod tests;
