//! Directory mode keeps the catalog alive while the existing desktop reader
//! owns input. Both views share the window, frame and event loop.
mod catalog;
mod favourites;
pub mod reader;
mod recent;
mod render;
mod state;

use self::catalog::{Catalog, PAGE};
use crate::{
    Result,
    window::{Shortcut, WindowView},
};
use sinopia_core::{
    BookId, Frame, Input, View,
    controls::{Cause, Change, Command},
};
use std::path::{Path, PathBuf};

pub type Opened<'a> = (BookId, Box<dyn WindowView + 'a>);

pub struct Browser<'a, F> {
    catalog: Catalog,
    reader: Option<Box<dyn WindowView + 'a>>,
    open: F,
}

impl<'a, F: FnMut(&Path, &Frame) -> Result<Opened<'a>>> Browser<'a, F> {
    pub fn new(root: PathBuf, open: F) -> Self {
        Self {
            catalog: Catalog::new(root, state::directory()),
            reader: None,
            open,
        }
    }

    fn select(&mut self, frame: &Frame) {
        let Some(book) = self.catalog.selected() else {
            self.catalog.rescan();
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
        } else {
            self.catalog.render(frame);
        }
    }

    fn library_title(&self) -> Option<String> {
        self.reader.is_none().then(|| {
            let name = self.catalog.selected().map_or("Library", |b| &b.title);
            format!("↑ ↓ select  •  ← → page  •  Enter open  •  {name}")
        })
    }

    fn advance(&mut self) -> bool {
        self.reader.is_none() && self.catalog.advance()
    }

    fn statistics_title(&self) -> Option<String> {
        self.reader.as_ref()?.statistics_title()
    }

    fn dictionary_open(&self) -> bool {
        self.reader
            .as_ref()
            .is_some_and(|view| view.dictionary_open())
    }

    fn menu_open(&self) -> bool {
        self.reader.as_ref().is_some_and(|view| view.menu_open())
    }

    fn lifecycle(&mut self, cause: Cause) {
        if let Some(view) = &mut self.reader {
            view.lifecycle(cause);
        }
    }

    fn shortcut(&mut self, key: Shortcut, frame: &Frame) -> Change {
        if let Some(view) = &mut self.reader {
            if matches!(key, Shortcut::Favourite | Shortcut::Filter) {
                return Change::None;
            }
            return view.shortcut(key, frame);
        }
        match key {
            Shortcut::Favourite => self.catalog.toggle_favourite(frame),
            Shortcut::Filter => self.catalog.toggle_filter(),
            Shortcut::Order => self.catalog.cycle(),
            Shortcut::Rescan => self.catalog.rescan(),
            Shortcut::Statistics | Shortcut::Dictionary => return Change::None,
        }
        Change::Redraw
    }

    fn command(&mut self, command: Command, frame: &Frame) -> Change {
        if let Some(view) = &mut self.reader {
            let change = view.command(command, frame);
            if change != Change::Exit {
                return change;
            }
            view.lifecycle(Cause::Close);
            self.reader = None;
            return Change::Redraw;
        }
        match command {
            Command::Back => return Change::Exit,
            Command::Select => self.select(frame),
            Command::Menu => self.catalog.cycle(),
            Command::Up => {
                self.catalog.step(Input::Previous, 1);
            }
            Command::Down => {
                self.catalog.step(Input::Next, 1);
            }
            Command::Left => {
                self.catalog.step(Input::Previous, PAGE);
            }
            Command::Right => {
                self.catalog.step(Input::Next, PAGE);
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
