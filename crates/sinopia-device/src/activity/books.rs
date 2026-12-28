//! Independent, read-only statistics cursor. A page holds at most N books
//! and one saved counter snapshot per row. Rendering never reopens a file.
use super::{duration, saved_totals};
use sinopia_core::Input;
use sinopia_storage::library::EpubShelf;
use std::{io, path::Path};

pub struct BookRow {
    pub time: String,
    pub turns: String,
    pub sessions: String,
    pub average: String,
}

pub struct BookWindow<const N: usize> {
    pub shelf: EpubShelf<N>,
    pub rows: Vec<BookRow>,
}

impl<const N: usize> BookWindow<N> {
    pub fn new(root: &Path, shelf: EpubShelf<N>) -> io::Result<Self> {
        let mut rows = Vec::new();
        rows.try_reserve_exact(N).map_err(io::Error::other)?;
        let mut view = Self { shelf, rows };
        view.load(root);
        Ok(view)
    }

    pub fn turn(&mut self, root: &Path, direction: Input) -> io::Result<bool> {
        if !self.shelf.turn_page(direction)? {
            return Ok(false);
        }
        self.load(root);
        Ok(true)
    }

    fn load(&mut self, root: &Path) {
        self.rows.clear();
        for book in self.shelf.books() {
            let totals = book.id.map(|id| saved_totals(root, id));
            self.rows.push(match totals {
                Some(Ok(Some(t))) => BookRow {
                    time: duration(t.active_ms),
                    turns: t.turns.to_string(),
                    sessions: t.sessions.to_string(),
                    average: t.average_session_ms().map_or_else(|| "—".into(), duration),
                },
                absent => BookRow {
                    time: if matches!(absent, Some(Ok(None))) {
                        "No history"
                    } else {
                        "Unavailable"
                    }
                    .into(),
                    turns: "—".into(),
                    sessions: "—".into(),
                    average: "—".into(),
                },
            });
        }
    }
}
