//! The same ordered rows drive drawing, keyboard focus and pointer selection.
use super::{Catalog, Shortcut};
use crate::DEFAULT_FONT;
use sinopia_core::{Frame, controls::draw_list};

pub(super) enum Action {
    Open,
    #[cfg(feature = "networking")]
    SyncProgress,
    Shortcut(Shortcut),
    SwitchFolder,
    Clear,
    Back,
}

pub(super) struct Actions {
    title: &'static str,
    pub rows: Vec<(&'static str, Action)>,
    pub focus: usize,
}

impl Actions {
    pub fn book(catalog: &Catalog) -> Self {
        let book = catalog.selected().unwrap();
        let favourite = if catalog.is_favourite(book) {
            "Remove favourite"
        } else {
            "Add favourite"
        };
        let finished = if catalog.is_finished(book) {
            "Mark unfinished"
        } else {
            "Mark finished"
        };
        let mut rows = vec![
            ("Open book", Action::Open),
            (favourite, Action::Shortcut(Shortcut::Favourite)),
            (finished, Action::Shortcut(Shortcut::Finished)),
        ];
        #[cfg(feature = "networking")]
        if book.locations.iter().any(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
        }) {
            rows.push(("KOReader sync…", Action::SyncProgress));
        }
        rows.push(("Back", Action::Back));
        Self {
            title: "Book actions",
            rows,
            focus: 0,
        }
    }

    pub fn library(catalog: &Catalog) -> Self {
        let favourites = if catalog.favourites_only {
            "Clear favourite filter"
        } else {
            "Favourites only"
        };
        let finished = if catalog.finished_only {
            "Clear finished filter"
        } else {
            "Finished only"
        };
        let search = if catalog.search.query().is_empty() {
            ("Search", Action::Shortcut(Shortcut::Search))
        } else {
            ("Clear search", Action::Clear)
        };
        let mut rows = vec![
            ("Change sort order", Action::Shortcut(Shortcut::Order)),
            (favourites, Action::Shortcut(Shortcut::Filter)),
            (finished, Action::Shortcut(Shortcut::FinishedFilter)),
            search,
            (
                "All book statistics",
                Action::Shortcut(Shortcut::Statistics),
            ),
            ("Rescan folder", Action::Shortcut(Shortcut::Rescan)),
        ];
        #[cfg(feature = "networking")]
        {
            rows.push(("OPDS catalog…", Action::Shortcut(Shortcut::Opds)));
            rows.push(("KOReader sync…", Action::Shortcut(Shortcut::Sync)));
        }
        rows.push(("Switch library folder…", Action::SwitchFolder));
        rows.push(("Back", Action::Back));
        Self {
            title: "Library options",
            rows,
            focus: 0,
        }
    }

    pub fn draw(&self, frame: &mut Frame) {
        let labels: Vec<_> = self.rows.iter().map(|row| row.0).collect();
        if let Err(error) = draw_list(frame, DEFAULT_FONT, self.title, &labels, self.focus) {
            eprintln!("sinopia: cannot draw library actions: {error}");
        }
    }
}
