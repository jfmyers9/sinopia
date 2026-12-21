//! Shared actions over a five-file shelf. Read storage on input, never on paint.
mod details;
use sinopia_core::{
    Frame, TextError,
    controls::{Change, Command, draw_list},
};
use sinopia_storage::library::{
    EpubShelf,
    marks::{self, Marks},
};
use std::path::{Path, PathBuf};

type Shelf = EpubShelf<5>;

#[derive(Default)]
pub struct Actions {
    root: PathBuf,
    focus: Option<usize>,
    flags: [Option<Marks>; 5],
    selected: usize,
    info: Vec<String>,
}

impl Actions {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            ..Self::default()
        }
    }
    /// Call on shelf creation and page changes.
    pub fn refresh(&mut self, shelf: &Shelf) {
        self.flags =
            std::array::from_fn(|i| marks::load(&self.root, shelf.books().get(i)?.id?).ok());
    }
    pub fn active(&self) -> bool {
        self.focus.is_some()
    }
    pub fn status(&self, index: usize, fallback: &'static str) -> &'static str {
        match self.flags.get(index).copied().flatten() {
            Some(Marks {
                favourite: true,
                finished: true,
            }) => "Fav · Done",
            Some(Marks {
                favourite: true, ..
            }) => "Favourite",
            Some(Marks { finished: true, .. }) => "Finished",
            _ => fallback,
        }
    }
    pub fn open(&mut self, shelf: &Shelf) -> Change {
        if shelf.selected().is_none() {
            return Change::None;
        }
        self.selected = shelf.focus();
        self.focus = Some(0);
        Change::Opened
    }
    pub fn command(&mut self, key: Command, shelf: &mut Shelf) -> Change {
        let Some(i) = self.focus else {
            return Change::None;
        };
        if matches!(key, Command::Back | Command::Menu)
            || (!self.info.is_empty() && key == Command::Select)
        {
            self.info.clear();
            self.focus = None;
            return Change::Closed;
        }
        if !self.info.is_empty() {
            return Change::None;
        }
        match key {
            Command::Up if i > 0 => self.focus = Some(i - 1),
            Command::Down if i < 3 => self.focus = Some(i + 1),
            Command::Select if i == 3 => {
                self.focus = None;
                return Change::Closed;
            }
            Command::Select => {
                let Some(id) = shelf.selected().and_then(|b| b.id) else {
                    self.info.push("No book ID".into());
                    return Change::Redraw;
                };
                if i == 2 {
                    self.info = details::lines(&self.root, id);
                } else if let Ok(mut flags) = marks::load(&self.root, id) {
                    if i == 0 {
                        flags.favourite = !flags.favourite;
                    } else {
                        flags.finished = !flags.finished;
                    }
                    if marks::save(&self.root, id, flags).is_ok() {
                        self.flags[self.selected] = Some(flags);
                        self.focus = None;
                        return Change::Closed;
                    }
                    self.info.push("Save failed".into());
                } else {
                    self.info.push("Read failed".into());
                }
            }
            _ => return Change::None,
        }
        Change::Redraw
    }
    pub fn draw(&self, frame: &mut Frame, font: &[u8]) -> Result<(), TextError> {
        let Some(i) = self.focus else { return Ok(()) };
        if !self.info.is_empty() {
            let mut rows: Vec<_> = self.info.iter().map(String::as_str).collect();
            rows.push("Back");
            return draw_list(frame, font, "Book details", &rows, rows.len() - 1);
        }
        let flags = self.flags[self.selected].unwrap_or_default();
        draw_list(
            frame,
            font,
            "Book actions",
            &[
                if flags.favourite {
                    "Unfavourite"
                } else {
                    "Favourite"
                },
                if flags.finished {
                    "Undo finished"
                } else {
                    "Mark finished"
                },
                "Statistics",
                "Back",
            ],
            i,
        )
    }
}
