//! Transient views over the same recent-aware shelf. Never replace a visible
//! window until the new one is ready. Scans are cancellable between batches.
use super::{Canvas, Press, Rect};
use crate::{Event, filesystem::FileHost};
use alloc::format;
use sinopia_core::{BookId, Frame, controls::Command, touch::Gesture};
use sinopia_device::shelf::{Actions, Flag};
use sinopia_storage::library::{
    EpubShelf,
    views::{Collection, Filter, Limits, Order, Origin, Scan},
};
use std::{io, path::Path};

type Shelf = EpubShelf<5>;
const LIMITS: Limits = Limits {
    files: 512,
    path_bytes: 128 * 1024,
};
const BATCH: usize = 32;
const FILTER: Rect = Rect(56, 192, 340, 88);
const SORT: Rect = Rect(410, 192, 313, 88);
const FILTERS: [Option<Filter>; 4] = [
    None,
    Some(Filter::Continue),
    Some(Filter::Favourites),
    Some(Filter::Finished),
];
const CANCEL: Rect = Rect(60, 1310, 324, 100);
const APPLY: Rect = Rect(424, 1310, 716, 100);
const FAV: Rect = Rect(60, 908, 520, 104);
const DONE: Rect = Rect(620, 908, 520, 104);
const MORE: Rect = Rect(60, 1052, 1080, 104);
const ALL: Rect = Rect(312, 776, 576, 104);
fn choice(i: usize) -> Rect {
    Rect(60 + 560 * (i % 2), 423 + 144 * (i / 2), 520, 112)
}
fn ordering(i: usize) -> Rect {
    Rect(60 + 368 * i, 908, 344, 112)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Selection {
    filter: Option<Filter>,
    order: Order,
}

enum Panel {
    Edit(Selection),
    Scan(Scan, Order),
    Book,
}

pub(in crate::filesystem) struct Views {
    pub(super) origin: Origin<5>,
    active: Selection,
    collection: Option<Collection>,
    panel: Option<Panel>,
    reload: bool,
    pub restore_home: bool,
    error: Option<&'static str>,
}

impl Views {
    pub fn new(shelf: &Shelf) -> Self {
        Self {
            origin: shelf.origin(),
            active: Selection::default(),
            collection: None,
            panel: None,
            reload: false,
            restore_home: false,
            error: None,
        }
    }
    pub fn modal(&self) -> bool {
        self.panel.is_some()
    }
    pub fn changed(&mut self) -> bool {
        core::mem::take(&mut self.reload)
    }
    pub fn custom(&self) -> bool {
        self.active != Selection::default()
    }
    pub fn home(&mut self, shelf: &mut Shelf, path: Option<&Path>) -> io::Result<()> {
        *shelf = self.origin.open(None, path)?;
        self.active = Selection::default();
        self.restore_home = false;
        self.collection = None;
        self.reload = true;
        self.error = None;
        Ok(())
    }

    fn install(
        &mut self,
        shelf: &mut Shelf,
        collection: Option<&Collection>,
        order: Order,
        focus: Option<&Path>,
    ) -> io::Result<()> {
        let paths = order.paths(collection, || self.origin.names(LIMITS))?;
        let next = self.origin.open(paths, focus)?;
        self.restore_home = true;
        self.active = Selection {
            filter: collection.map(|c| c.filter),
            order,
        };
        *shelf = next;
        self.reload = true;
        Ok(())
    }

    fn apply(
        &mut self,
        shelf: &mut Shelf,
        host: &FileHost,
        root: &Path,
        last: Option<BookId>,
    ) -> io::Result<()> {
        let (mut scan, order) = match self.panel.take() {
            Some(Panel::Edit(selection)) => {
                if selection == self.active {
                    return Ok(());
                }
                if let Some(filter) = selection.filter {
                    if Some(filter) == self.active.filter {
                        return self.reorder(shelf, selection.order, None);
                    }
                    (
                        Scan::new(self.origin.names(LIMITS)?, filter)?,
                        selection.order,
                    )
                } else {
                    let focus = selected_path(shelf).map(Path::to_path_buf);
                    self.install(shelf, None, selection.order, focus.as_deref())?;
                    self.collection = None;
                    return Ok(());
                }
            }
            Some(Panel::Scan(scan, order)) => (scan, order),
            _ => return Ok(()),
        };
        if !scan.advance(BATCH, root, host, last)? {
            self.panel = Some(Panel::Scan(scan, order));
            return Ok(());
        }
        let collection = scan.finish();
        let focus = selected_path(shelf).map(Path::to_path_buf);
        self.install(shelf, collection.as_ref(), order, focus.as_deref())?;
        self.collection = collection;
        Ok(())
    }

    fn reorder(
        &mut self,
        shelf: &mut Shelf,
        order: Order,
        removed: Option<BookId>,
    ) -> io::Result<()> {
        let focus = match removed {
            Some(id) => shelf.neighbour(id),
            None => selected_path(shelf),
        }
        .map(Path::to_path_buf);
        let collection = self.collection.take();
        let result = self.install(shelf, collection.as_ref(), order, focus.as_deref());
        self.collection = collection;
        result
    }

    pub fn prune(&mut self, shelf: &mut Shelf, actions: &Actions) {
        let Some(id) = shelf.selected().and_then(|book| book.id) else {
            return;
        };
        if let Some(collection) = &mut self.collection
            && let Some(flags) = actions.flags(shelf.focus())
            && collection.prune(id, flags)
            && self.reorder(shelf, self.active.order, Some(id)).is_err()
        {
            self.error = Some("Cannot refresh this collection.");
        }
    }

    pub fn open_book(&mut self) {
        self.panel = Some(Panel::Book);
        self.error = None;
    }

    pub fn toolbar(&mut self, x: usize, y: usize, empty: bool) -> bool {
        self.error = None;
        if FILTER.contains(x, y) || SORT.contains(x, y) {
            self.panel = Some(Panel::Edit(self.active));
            true
        } else if empty && self.active.filter.is_some() && ALL.contains(x, y) {
            self.panel = Some(Panel::Edit(Selection {
                filter: None,
                ..self.active
            }));
            true
        } else {
            false
        }
    }

    pub fn input(
        &mut self,
        event: Event,
        frame: &Frame,
        shelf: &mut Shelf,
        host: &FileHost,
        root: &Path,
        last: Option<BookId>,
    ) -> Press {
        use Press::*;
        let (x, y) = match event {
            Event::Command(Command::Back) => {
                self.panel = None;
                return Paint;
            }
            Event::Touch(Gesture::Tap(x, y)) => (
                usize::from(x) * 1200 / frame.width(),
                usize::from(y) * 1600 / frame.height(),
            ),
            _ => return Miss,
        };
        let hit = |r: Rect| r.contains(x, y);
        if hit(CANCEL) {
            self.panel = None;
            return Paint;
        }
        match &mut self.panel {
            Some(Panel::Edit(choice_state)) => {
                if let Some(i) = (0..4).find(|&i| hit(choice(i))) {
                    choice_state.filter = FILTERS[i];
                    return Paint;
                }
                if let Some(i) = (0..3).find(|&i| hit(ordering(i))) {
                    choice_state.order = Order::ALL[i];
                    return Paint;
                }
            }
            Some(Panel::Book) => {
                let action = if hit(FAV) {
                    Toggle(Flag::Favourite)
                } else if hit(DONE) {
                    Toggle(Flag::Finished)
                } else if hit(MORE) {
                    Key(Command::Menu)
                } else if hit(APPLY) {
                    Key(Command::Select)
                } else {
                    return Miss;
                };
                self.panel = None;
                return action;
            }
            _ => {}
        }
        if !hit(APPLY) {
            return Miss;
        }
        if let Err(error) = self.apply(shelf, host, root, last) {
            self.error = Some(if error.kind() == io::ErrorKind::FileTooLarge {
                "View too large. Browse in recent order."
            } else {
                "Could not read this view. Try again."
            });
        }
        Paint
    }

    pub fn header(&self, c: &mut Canvas, empty: bool) {
        let filter = self.active.filter;
        let name = match filter {
            Some(Filter::Continue) => "Continue",
            Some(f) => f.title(),
            None => "All books",
        };
        for (r, label, active) in [
            (FILTER, name, filter.is_some()),
            (SORT, self.active.order.label("Recent"), false),
        ] {
            let Rect(x, y, w, h) = r;
            c.outline(r, 3);
            c.label(36, label, x + 12..x + w - 55, y + h / 2, true);
            let cx = x + w - 40;
            c.line((cx - 12, y + 38), (cx, y + 50), 4);
            c.line((cx, y + 50), (cx + 12, y + 38), 4);
            if active {
                c.invert(r)
            }
        }
        if empty && let Some(f) = filter {
            c.title(62, f.empty(), 56..1144, 638, true);
            c.button(ALL, "Change filters", false);
        }
        if let Some(message) = self.error {
            c.label(32, message, 60..1140, 1424, true)
        }
    }

    pub fn draw(
        &self,
        c: &mut Canvas,
        shelf: &Shelf,
        actions: &Actions,
        art: Option<&Frame>,
        progress: &str,
        resumable: bool,
    ) {
        c.frame.clear();
        match &self.panel {
            Some(Panel::Edit(selection)) => {
                c.title(74, "Library view", 60..1140, 146, false);
                c.fill(Rect(60, 230, 1080, 4), 0);
                c.title(55, "Show", 60..1140, 338, false);
                for (i, f) in FILTERS.into_iter().enumerate() {
                    c.button(
                        choice(i),
                        f.map_or("All books", Filter::title),
                        selection.filter == f,
                    )
                }
                c.title(55, "Sort by", 60..1140, 815, false);
                for (i, order) in Order::ALL.into_iter().enumerate() {
                    c.button(ordering(i), order.label("Recent"), selection.order == order)
                }
                c.label(
                    32,
                    "These choices last until you return Home.",
                    60..1140,
                    1130,
                    false,
                );
                c.button(APPLY, "Show books", true);
            }
            Some(Panel::Scan(scan, _)) => {
                c.title(70, scan.filter().title(), 60..1140, 562, true);
                c.label(
                    44,
                    &format!("{} files left to check", scan.remaining()),
                    60..1140,
                    714,
                    true,
                );
                c.button(APPLY, "Continue search", true);
            }
            Some(Panel::Book) => {
                let Some(book) = shelf.selected() else { return };
                c.cover(art, Rect(420, 87, 360, 510), &book.title);
                c.lines(58, &book.title, 60..1140, 686);
                c.label(37, &book.author, 60..1140, 777, false);
                c.label(34, progress, 60..1140, 839, false);
                let flags = actions.flags(shelf.focus()).unwrap_or_default();
                c.button(FAV, flags.favourite_action(), flags.favourite);
                c.button(DONE, flags.finished_action(), flags.finished);
                c.button(MORE, "More actions", false);
                c.button(APPLY, flags.open_action(resumable), true);
            }
            None => return,
        }
        c.fill(Rect(60, 1254, 1080, 3), 0);
        c.button(CANCEL, "Cancel", false);
    }
}
fn selected_path(shelf: &Shelf) -> Option<&Path> {
    shelf.selected()?.locations.first().map(|p| p.as_path())
}
