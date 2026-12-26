//! Daily-only views. Card order needs no index. Sorting reads names only.
//! Only explicit collection requests inspect publication identities, with
//! one cancellable batch per poll. No index is saved to the card.
use super::{Browser, Button, Card, Current, Layout, Preference, Shelf, book_dirs};
use alloc::{boxed::Box, vec::Vec};
use sinopia_core::{BookId, EpubLimits, Frame, Input, Publication, TextError, controls::draw_list};
use sinopia_storage::{
    ReadSeekReader,
    library::{EpubFiles, marks},
};
use std::{fs::File, io, path::Path, sync::Arc};

const MAX_FILES: usize = 128;
const PATH_BYTES: usize = 24 * 1024;
const SCAN_BATCH: usize = 5;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Order {
    #[default]
    Card,
    Ascending,
    Descending,
}

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    Favourites,
    Finished,
}

impl Filter {
    fn matches(self, flags: marks::Marks) -> bool {
        match self {
            Self::Favourites => flags.favourite,
            Self::Finished => flags.finished,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Favourites => "Favourites",
            Self::Finished => "Finished",
        }
    }
}

type Paths = Vec<Arc<Path>>;
struct Collection {
    filter: Filter,
    // Keep native order and every matching copy. Share the paths with
    // the sorted shelf so switching order never needs a second ID scan.
    members: Vec<(Arc<Path>, BookId)>,
}

struct Scan {
    result: Collection,
    files: alloc::vec::IntoIter<Arc<Path>>,
}

fn names(card: &Card<'_>) -> io::Result<Paths> {
    let mut paths = Paths::new();
    let mut left = PATH_BYTES;
    paths
        .try_reserve_exact(MAX_FILES)
        .map_err(io::Error::other)?;
    for dir in book_dirs(card)? {
        for file in EpubFiles::open(&dir)? {
            let file = file?;
            left = left
                .checked_sub(file.as_os_str().len())
                .ok_or(io::ErrorKind::FileTooLarge)?;
            if paths.len() == MAX_FILES {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            paths.push(Arc::from(file));
        }
    }
    Ok(paths)
}

impl Scan {
    fn new(card: &Card<'_>, filter: Filter) -> io::Result<Self> {
        let paths = names(card)?;
        let mut members = Vec::new();
        members
            .try_reserve_exact(paths.len())
            .map_err(io::Error::other)?;
        Ok(Self {
            result: Collection { filter, members },
            files: paths.into_iter(),
        })
    }

    fn advance(&mut self, card: &Card<'_>) -> io::Result<bool> {
        let root = card.root.join("Sinopia");
        for path in self.files.by_ref().take(SCAN_BATCH) {
            // The card may have changed between polls.
            #[cfg(not(target_os = "espidf"))]
            if !path.symlink_metadata()?.is_file() {
                return Err(io::ErrorKind::NotFound.into());
            }
            let file = File::open(&path)?;
            let id =
                match Publication::with_limits(ReadSeekReader::new(file), EpubLimits::embedded()) {
                    Ok(book) => book.book_id(),
                    Err(sinopia_core::EpubError::Storage(error)) => {
                        return Err(io::Error::other(error));
                    }
                    Err(_) => continue,
                };
            if self.result.filter.matches(marks::load(&root, id)?) {
                self.result.members.push((path, id));
            }
        }
        Ok(self.files.len() == 0)
    }
}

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
            Self::All => ("Library view", 0..9),
            Self::Layout => ("Layout", 0..3),
            Self::Order => ("Sort by", 3..6),
            Self::Filter => ("Collection", 6..9),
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

impl Order {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Card => "Card order",
            Self::Ascending => "File A–Z",
            Self::Descending => "File Z–A",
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
        match self.collection.as_ref().map(|c| c.filter) {
            None => "No EPUBs found",
            Some(Filter::Favourites) => "No favourites",
            Some(Filter::Finished) => "No finished books",
        }
    }

    pub(super) fn collection(&self) -> Option<&'static str> {
        self.collection.as_ref().map(|c| c.filter.title())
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
        let Some(i) = sinopia_core::touch::list_row(frame, self.count(), x, y) else {
            return false;
        };
        self.focus = Some(i);
        true
    }

    pub(super) fn draw(&self, frame: &mut Frame, layout: Layout) -> Result<(), TextError> {
        const FONT: &[u8] = sinopia_fonts::SANS;
        frame.clear();
        let focus = self.focus.unwrap_or_default();
        if let Some(scan) = &self.scan {
            let title = match scan.result.filter {
                Filter::Favourites => "Finding favourites…",
                Filter::Finished => "Finding finished books…",
            };
            return draw_list(frame, FONT, title, &["Cancel"], focus);
        }
        let filter = self.collection.as_ref().map(|c| c.filter);
        let rows = [
            if layout == Layout::List {
                "• Cover list"
            } else {
                "Cover list"
            },
            if layout == Layout::Grid {
                "• Cover grid"
            } else {
                "Cover grid"
            },
            if layout == Layout::Compact {
                "• Compact list"
            } else {
                "Compact list"
            },
            if self.order == Order::Card {
                "• Card order"
            } else {
                "Card order"
            },
            if self.order == Order::Ascending {
                "• File A–Z"
            } else {
                "File A–Z"
            },
            if self.order == Order::Descending {
                "• File Z–A"
            } else {
                "File Z–A"
            },
            if filter.is_none() {
                "• All books"
            } else {
                "All books"
            },
            if filter == Some(Filter::Favourites) {
                "• Favourites"
            } else {
                "Favourites"
            },
            if filter == Some(Filter::Finished) {
                "• Finished"
            } else {
                "Finished"
            },
        ];
        let (title, range) = self.menu.options();
        let mut shown = ["Back"; 10];
        shown[..range.len()].copy_from_slice(&rows[range]);
        draw_list(frame, FONT, title, &shown[..self.count()], focus)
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
    let mut paths = if let Some(collection) = collection {
        let mut paths = Paths::new();
        paths
            .try_reserve_exact(collection.members.len())
            .map_err(io::Error::other)?;
        paths.extend(collection.members.iter().map(|(path, _)| path.clone()));
        paths
    } else if order == Order::Card {
        return card_order(card, focus, layout);
    } else {
        names(card)?
    };
    if order != Order::Card {
        paths.sort_unstable_by(|a, b| {
            fn name(p: &Path) -> impl Iterator<Item = u8> + '_ {
                p.file_name()
                    .unwrap()
                    .as_encoded_bytes()
                    .iter()
                    .map(u8::to_ascii_lowercase)
            }
            name(a).cmp(name(b)).then_with(|| a.cmp(b))
        });
        if order == Order::Descending {
            paths.reverse();
        }
    }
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
            Err(_) if order != Order::Card => {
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
                    order = [Order::Card, Order::Ascending, Order::Descending][index - 3];
                    keep = true;
                }
                6 => {}
                7 | 8 => {
                    self.views.scan = Some(Box::new(Scan::new(
                        card,
                        if index == 7 {
                            Filter::Favourites
                        } else {
                            Filter::Finished
                        },
                    )?));
                }
                _ => return Ok(()),
            }
        }
        if let Some(scan) = &mut self.views.scan {
            if !scan.advance(card)? {
                self.views.focus = Some(0);
                return Ok(());
            }
            collection = self.views.scan.take().map(|s| s.result);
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
            .is_ok_and(|flags| !collection.filter.matches(flags))
        {
            return false;
        }
        let neighbour = shelf
            .books()
            .iter()
            .skip(shelf.focus() + 1)
            .chain(shelf.books().iter().rev())
            .find(|b| b.id != Some(id))
            .map(|b| b.locations[0].as_path());
        collection.members.retain(|(_, member)| *member != id);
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
