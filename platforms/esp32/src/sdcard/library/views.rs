//! Daily-only views. Card order needs no index. Sorting reads names only.
//! Only explicit collection requests inspect publication identities, with
//! one cancellable batch per poll. No index is saved to the card.
use super::{Browser, Button, Card, Current, Layout, Preference, Shelf, book_dirs};
use alloc::boxed::Box;
use sinopia_core::{Frame, Input, TextError, controls::draw_list};
pub(super) use sinopia_storage::library::views::Order;
use sinopia_storage::library::{
    marks,
    views::{Collection, Filter, Limits, Scan},
};
use std::{io, path::Path};

const LIMITS: Limits = Limits {
    files: 128,
    path_bytes: 24 * 1024,
};
const SCAN_BATCH: usize = 5;

#[derive(Clone, Copy, Default)]
pub(super) enum Menu {
    #[default]
    All,
    Layout,
    Order,
    Filter,
}

impl Menu {
    fn options(self) -> (&'static str, core::ops::Range<usize>) {
        match self {
            Self::All => ("Library view", 0..10),
            Self::Layout => ("Layout", 0..3),
            Self::Order => ("Sort by", 3..6),
            Self::Filter => ("Collection", 6..10),
        }
    }

    pub(super) fn at(x: u16, y: u16) -> Option<Self> {
        match (x, y) {
            (112..=367, 0..=63) => Some(Self::All),
            (388..=467, 0..=63) => Some(Self::Layout),
            (12..=231, 70..=125) => Some(Self::Filter),
            (248..=467, 70..=125) => Some(Self::Order),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Views {
    pub(super) order: Order,
    collection: Option<Collection>,
    focus: Option<usize>,
    menu: Menu,
    scan: Option<Box<Scan>>,
}

impl Views {
    pub(super) fn active(&self) -> bool {
        self.focus.is_some()
    }
    pub(super) fn open(&mut self, menu: Menu) {
        self.menu = menu;
        self.focus = Some(0);
    }
    pub(super) fn close(&mut self) {
        self.focus = None;
        self.scan = None;
    }

    pub(super) fn empty(&self) -> &'static str {
        self.collection
            .as_ref()
            .map_or("No EPUBs found", |c| c.filter.empty())
    }

    pub(super) fn collection(&self) -> Option<Filter> {
        self.collection.as_ref().map(|c| c.filter)
    }

    pub(super) fn scanning(&self) -> bool {
        self.scan.is_some()
    }

    fn count(&self) -> usize {
        if self.scanning() {
            1
        } else {
            self.menu.options().1.len() + 1
        }
    }

    pub(super) fn tap(&mut self, frame: &Frame, x: u16, y: u16) -> bool {
        let i = if self.scanning() {
            let Some(i) = sinopia_core::touch::list_row(frame, 1, x, y) else {
                return false;
            };
            i
        } else {
            let (top, step) = self.geometry();
            let Some(dy) = usize::from(y).checked_sub(top) else {
                return false;
            };
            if !(30..450).contains(&x) || dy / step >= self.count() {
                return false;
            }
            dy / step
        };
        self.focus = Some(i);
        true
    }

    // Keep the familiar first three targets for the quick pickers. The
    // button-accessible combined menu needs eleven rows on a single screen.
    fn geometry(&self) -> (usize, usize) {
        if matches!(self.menu, Menu::All) {
            (96, 61)
        } else {
            (304, 64)
        }
    }

    pub(super) fn draw(&self, frame: &mut Frame, layout: Layout) -> Result<(), TextError> {
        const FONT: &[u8] = sinopia_fonts::SANS;
        frame.clear();
        let focus = self.focus.unwrap_or_default();
        if let Some(scan) = &self.scan {
            let title = match scan.filter() {
                Filter::Continue => "Finding books in progress…",
                Filter::Favourites => "Finding favourites…",
                Filter::Finished => "Finding finished books…",
            };
            return draw_list(frame, FONT, title, &["Cancel"], focus);
        }
        use sinopia_core::controls::bookshelf::Labels;
        let (title, range) = self.menu.options();
        let (first, step) = self.geometry();
        let filter = self.collection.as_ref().map(|c| c.filter);
        let heading = Labels::new(super::FONT)?;
        let sans = Labels::new(FONT)?;
        heading.line(frame, 44., title, 36..444, first - 48, false);
        let mut paint = super::portrait::Paint {
            frame,
            title: heading,
            label: sans,
        };
        for (i, item) in range.chain([10]).enumerate() {
            let (name, chosen) = match item {
                0..=2 => {
                    let v = Layout::ALL[item];
                    (v.label(), v == layout)
                }
                3..=5 => {
                    let v = Order::ALL[item - 3];
                    (v.label("Card order"), v == self.order)
                }
                6 => ("All books", filter.is_none()),
                7..=9 => {
                    let v = Filter::ALL[item - 7];
                    (v.title(), Some(v) == filter)
                }
                _ => ("Back", false),
            };
            let y = first + i * step;
            paint.bar(
                30,
                y,
                420,
                if matches!(item, 0 | 3 | 6 | 10) { 3 } else { 1 },
            );
            if i == focus {
                paint.bar(30, y + 8, 6, step - 16);
            }
            paint
                .label
                .line(paint.frame, 29., name, 54..390, y + step / 2, false);
            if item != 10 {
                paint.outline(402, y + step / 2 - 12, 24, 24);
                if chosen {
                    paint.bar(407, y + step / 2 - 7, 14, 14)
                }
            }
        }
        Ok(())
    }
}

fn card_order(card: &Card<'_>, focus: Option<&Path>, layout: Layout) -> io::Result<Shelf> {
    let (dirs, count) = super::super::scan_dirs(card, &|| Ok(()))?;
    Shelf::open_directory_window(dirs, count, focus, layout.size())
}

fn ordered(
    card: &Card<'_>,
    order: Order,
    layout: Layout,
    collection: Option<&Collection>,
    focus: Option<&Path>,
) -> io::Result<Shelf> {
    let Some(paths) = order.paths(collection, || LIMITS.directories(book_dirs(card)?))? else {
        return card_order(card, focus, layout);
    };
    Shelf::open_paths_window(paths, focus, layout.size())
}

impl Browser {
    // A download can invalidate a collection snapshot. Show all files in
    // the chosen order on rescan, without starting a background ID scan.
    pub(super) fn rescan(
        card: &Card<'_>,
        focus: Option<&Path>,
        pref: Preference,
    ) -> io::Result<Self> {
        let Preference { order, layout } = pref;
        let mut browser = Self {
            layout,
            ..Self::default()
        };
        browser.shelf = Some(match ordered(card, order, layout, None, focus) {
            Ok(shelf) => {
                browser.views.order = order;
                shelf
            }
            Err(_) if order != Order::Native => {
                browser.message = Some("Using card order");
                card_order(card, focus, layout)?
            }
            Err(e) => return Err(e),
        });
        Ok(browser)
    }

    pub(super) fn view_input(
        &mut self,
        button: Button,
        card: &Card<'_>,
        current: Current<'_>,
    ) -> bool {
        let Some(focus) = self.views.focus else {
            return false;
        };
        self.message = None;
        if self.views.scanning() {
            if matches!(button, Button::Page(_)) {
                return false;
            }
            self.views.close();
            return true;
        }
        match button {
            Button::Page(direction) => {
                let count = self.views.count();
                let step = if direction == Input::Next {
                    1
                } else {
                    count - 1
                };
                self.views.focus = Some((focus + step) % count);
                return true;
            }
            Button::Middle => {
                self.advance_view(focus, card, current);
                return true;
            }
            Button::HoldMiddle | Button::Tools => {}
        }
        self.views.close();
        true
    }

    pub(super) fn advance_view(&mut self, focus: usize, card: &Card<'_>, current: Current<'_>) {
        if let Err(error) = self.apply_view(focus, card, current) {
            self.message = Some(match error.kind() {
                io::ErrorKind::FileTooLarge => "View too large · Use card order",
                io::ErrorKind::InvalidData => "Cannot read library marks",
                _ => "Cannot read library view",
            });
        }
        if !self.views.scanning() || self.message.is_some() {
            self.views.close();
        }
    }

    fn apply_view(
        &mut self,
        index: usize,
        card: &Card<'_>,
        current: Current<'_>,
    ) -> io::Result<()> {
        let mut order = self.views.order;
        let mut collection = None;
        let mut keep = false;
        if !self.views.scanning() {
            let Some(index) = self.views.menu.options().1.nth(index) else {
                return Ok(());
            };
            match index {
                0..=2 => return self.change_layout(Layout::ALL[index], card, current, || Ok(())),
                3..=5 => {
                    order = Order::ALL[index - 3];
                    keep = true;
                }
                6 => {}
                7..=9 => {
                    self.views.scan = Some(Box::new(Scan::new(
                        LIMITS.directories(book_dirs(card)?)?,
                        Filter::ALL[index - 7],
                    )?));
                }
                _ => return Ok(()),
            }
        }
        if let Some(scan) = &mut self.views.scan {
            if !scan.advance(
                SCAN_BATCH,
                &card.root.join("Sinopia"),
                &card.progress,
                current.path.map(|_| current.id),
            )? {
                self.views.focus = Some(0);
                return Ok(());
            }
            collection = self.views.scan.take().and_then(|s| s.finish());
        }
        let selected = self.shelf.as_ref().and_then(Shelf::selected);
        let focus = selected
            .and_then(|b| current.location(b).or_else(|| b.locations.first()))
            .map(|p| p.as_path())
            .or(current.path);
        let active = if keep {
            self.views.collection.as_ref()
        } else {
            collection.as_ref()
        };
        let shelf = ordered(card, order, self.layout, active, focus)?;
        self.shelf = Some(shelf);
        if !keep {
            self.views.collection = collection;
        }
        self.views.order = order;
        self.refresh(card, current);
        Ok(())
    }

    pub(super) fn change_layout(
        &mut self,
        layout: Layout,
        card: &Card<'_>,
        current: Current<'_>,
        before_install: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        if self.layout == layout {
            return before_install();
        }
        let focus = self
            .shelf
            .as_ref()
            .and_then(Shelf::selected)
            .and_then(|book| book.locations.first())
            .map(|p| p.as_path())
            .or(current.path);
        let shelf = ordered(
            card,
            self.views.order,
            layout,
            self.views.collection.as_ref(),
            focus,
        )?;
        // A Settings action above a hidden shelf can fail to persist.
        // Do not abandon its old cursor or pixels before the write succeeds.
        before_install()?;
        self.shelf = Some(shelf);
        self.layout = layout;
        self.grid = (layout != Layout::Compact).then(super::grid::Grid::default);
        self.refresh(card, current);
        Ok(())
    }

    // Removing a mark removes every matching copy. Keep a neighbouring
    // row when possible, otherwise return to the first page.
    pub(super) fn prune(&mut self, card: &Card<'_>, current: Current<'_>) -> bool {
        let Some(collection) = &mut self.views.collection else {
            return false;
        };
        let Some(shelf) = &self.shelf else {
            return false;
        };
        let Some(id) = shelf.selected().and_then(|b| b.id) else {
            return false;
        };
        if !marks::load(&card.root.join("Sinopia"), id)
            .is_ok_and(|flags| collection.prune(id, flags))
        {
            return false;
        }
        let neighbour = shelf.neighbour(id);
        match ordered(
            card,
            self.views.order,
            self.layout,
            Some(collection),
            neighbour,
        ) {
            Ok(next) => {
                self.shelf = Some(next);
                self.refresh(card, current);
                self.message = None;
            }
            Err(_) => self.message = Some("Cannot refresh collection"),
        }
        true
    }
}
