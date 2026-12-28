//! The fluid desktop shelf. The catalog remains the sole owner of ordering,
//! filtering, focus and book identity. Only visible books need previews.
mod cache;
pub(crate) mod canvas;
pub(crate) mod dashboard;
mod exchange;
pub(super) mod notebook;
mod paint;
#[cfg(target_os = "macos")]
pub(super) use paint::display_title;
#[cfg(feature = "networking")]
pub(crate) use paint::printed_jacket;
mod panel;
#[cfg(test)]
mod tests;

use super::{
    Actions, Browser, Catalog, Mark, Opened, Result, Shortcut, WindowView, search::Search, state,
};
use cache::Cache;
use canvas::{Canvas, Face};
use sinopia_core::{
    Frame, Input,
    controls::{Change, Command},
    touch::{Direction, Gesture},
};
use std::{cell::RefCell, io::Read, path::Path};
use winit::keyboard::{Key, NamedKey};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Rect(
    pub(crate) i32,
    pub(crate) i32,
    pub(crate) i32,
    pub(crate) i32,
);
impl Rect {
    pub(crate) fn contains(self, x: i32, y: i32) -> bool {
        x >= self.0 && y >= self.1 && x < self.0 + self.2 && y < self.1 + self.3
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    All,
    Continue,
    Favourites,
    Finished,
    Collections,
    Grid(bool),
    Options,
    Devices,
    Statistics,
    #[cfg(feature = "networking")]
    Catalog,
    #[cfg(feature = "networking")]
    Sync,
    Search,
    Clear,
    Sort,
    Page(Input),
    Open(usize),
    Info(usize),
    Inspect(usize),
    Details,
    ReadSelected,
    ToggleFavourite,
    ToggleFinished,
    Item(usize),
    Manage(usize),
    Back,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Devices,
    Details,
    Options,
    Folders,
    Collections { assign: bool },
    Manage(usize),
    Edit { rename: Option<usize>, assign: bool },
    Delete(usize),
}

#[derive(Default)]
pub(super) struct Shelf {
    pub enabled: bool,
    pub cache: Cache,
    pub exchange: exchange::Exchange,
    list: bool,
    pub(super) scale: f32,
    columns: usize,
    panel: Option<Panel>,
    focus: usize,
    field: Search,
    error: Option<&'static str>,
    hits: RefCell<Vec<(Rect, Hit)>>,
    rows: usize,
    panel_rows: usize,
}

// Use logical points for both the page capacity and the painted hit targets.
fn inspector_width(width: usize, height: usize) -> usize {
    if width >= 960 && height >= 650 {
        304
    } else {
        0
    }
}

const VIEW_FILE: &str = "library-view-v1";
impl Shelf {
    #[cfg(target_os = "macos")]
    pub(super) fn book_frame(&self, index: usize, frame: &Frame) -> [f64; 4] {
        let sx = f64::from(self.scale) / frame.width() as f64;
        let sy = f64::from(self.scale) / frame.height() as f64;
        self.hits
            .borrow()
            .iter()
            .find_map(|(Rect(x, y, w, h), hit)| {
                (*hit == Hit::Open(index)).then(|| {
                    [
                        f64::from(*x) * sx,
                        f64::from(*y) * sy,
                        f64::from(*w) * sx,
                        f64::from(*h) * sy,
                    ]
                })
            })
            .unwrap_or_default()
    }

    pub fn layout(
        &mut self,
        frame: &Frame,
        scale: u16,
        catalog: &mut Catalog,
        state: Option<&Path>,
    ) {
        if !self.enabled {
            self.enabled = true;
            let mut buf = [0; 5];
            self.list = state
                .and_then(|dir| std::fs::File::open(dir.join(VIEW_FILE)).ok())
                .is_some_and(|mut file| file.read_exact(&mut buf).is_ok() && buf == *b"list ");
        }
        self.scale = (scale as f32 / 100.)
            .min(frame.width() as f32 / 320.)
            .min(frame.height() as f32 / 360.);
        let width = (frame.width() as f32 / self.scale) as usize;
        let height = (frame.height() as f32 / self.scale) as usize;
        self.panel_rows = ((height.min(715) - 162) / 42).max(3);
        self.columns = if self.list {
            1
        } else {
            ((width - inspector_width(width, height) - 24) / 165).clamp(2, 8)
        };
        self.rows = ((height - 196) / if self.list { 86 } else { 252 })
            .clamp(1, cache::MAX_PAGE / self.columns);
        catalog.set_page_size(self.rows * self.columns);
    }

    pub fn modal(&self) -> bool {
        self.panel.is_some()
    }
    pub fn folders_open(&self) -> bool {
        self.panel == Some(Panel::Folders)
    }
    pub fn folders_changed(&mut self) {
        if self.folders_open() {
            self.show(Some(Panel::Folders));
        }
    }
    pub fn editing(&self) -> bool {
        self.field.focused()
    }
    pub fn reset(&mut self) {
        self.show(None);
        self.cache.clear();
    }
    fn show(&mut self, panel: Option<Panel>) {
        self.exchange = exchange::Exchange::default();
        self.panel = panel;
        self.focus = 0;
        self.field = Search::default();
        self.error = None;
        if let Some(Panel::Edit { .. }) = panel {
            self.field.focus();
        }
    }
    fn panel_title(&self, p: Panel) -> &'static str {
        if self.exchange.choosing_copy() {
            return "Choose EPUB copy";
        }
        #[cfg(feature = "networking")]
        if self.exchange.showing_pending() {
            return "Pending sync";
        }
        p.title()
    }
    pub fn title(&self) -> Option<String> {
        self.panel.map(|p| {
            if self.editing() {
                format!("Collection name — {}", self.field.query())
            } else {
                self.panel_title(p).into()
            }
        })
    }
    pub fn draw(
        &self,
        catalog: &Catalog,
        pixels: &mut [u32],
        width: usize,
        paper: u32,
        ink: u32,
        pending: &[sinopia_core::BookId],
    ) {
        let mut c = Canvas::new(pixels, width, self.scale, paper, ink);
        if let Some(panel) = self.panel {
            self.draw_panel(catalog, &mut c, panel)
        } else {
            self.draw_books(catalog, &mut c, pending);
        }
        *self.hits.borrow_mut() = c.hits;
    }
}

impl<'a, F: FnMut(&Path, &Frame, u16, Option<sinopia_core::BookId>) -> Result<Opened<'a>>>
    Browser<'a, F>
{
    pub(super) fn shelf_touch(&mut self, gesture: Gesture, frame: &Frame) -> Change {
        let (x, y) = match gesture {
            Gesture::Swipe(dir) => {
                return self.command(
                    Command::Turn(match dir {
                        Direction::Up | Direction::Left => Input::Next,
                        Direction::Right | Direction::Down => Input::Previous,
                    }),
                    frame,
                );
            }
            Gesture::Tap(x, y) | Gesture::Hold(x, y) => (x, y),
        };
        let scale = self.shelf.scale;
        let hit = self
            .shelf
            .hits
            .borrow()
            .iter()
            .rev()
            .find(|(r, _)| r.contains((x as f32 / scale) as i32, (y as f32 / scale) as i32))
            .map(|(_, hit)| *hit);
        let Some(mut hit) = hit else {
            return Change::None;
        };
        if matches!(gesture, Gesture::Hold(..)) {
            hit = match hit {
                Hit::Open(i) | Hit::Info(i) | Hit::Inspect(i) => Hit::Info(i),
                _ => return Change::None,
            };
        }
        self.shelf_hit(hit, frame)
    }

    pub(super) fn shelf_key(&mut self, key: &Key, frame: &Frame) -> Change {
        match key {
            Key::Named(NamedKey::Enter) => self.choose_item(0, frame),
            Key::Named(NamedKey::Escape) => self.panel_back(),
            _ => {
                self.shelf.field.edit(key);
                self.shelf.error = None;
                Change::Redraw
            }
        }
    }

    pub(super) fn shelf_shortcut(&mut self, key: &Shortcut, frame: &Frame) -> Option<Change> {
        let hit = match key {
            Shortcut::Details => Hit::Details,
            Shortcut::Devices => Hit::Devices,
            Shortcut::Collections => Hit::Collections,
            Shortcut::Continue => Hit::Continue,
            Shortcut::Grid => Hit::Grid(true),
            Shortcut::List => Hit::Grid(false),
            Shortcut::Reader(crate::window::ReaderAction::Match(_)) => Hit::Grid(self.shelf.list),
            _ => return None,
        };
        Some(self.shelf_hit(hit, frame))
    }

    fn shelf_hit(&mut self, hit: Hit, frame: &Frame) -> Change {
        if hit != Hit::Search {
            self.catalog.search.finish();
        }
        match hit {
            Hit::Item(i) => return self.choose_item(i, frame),
            Hit::Manage(index) => self.shelf.show(Some(Panel::Manage(index))),
            Hit::Back => return self.panel_back(),
            Hit::Page(input) => return self.command(Command::Turn(input), frame),
            Hit::Grid(grid) => {
                self.shelf.list = !grid;
                if let Some(dir) = self.state.as_ref() {
                    let key = String::from(if grid { "grid" } else { "list" });
                    if state::save_records(dir, VIEW_FILE, [(&key, &String::new())]).is_err() {
                        self.catalog.message = Some("View preference could not be saved".into());
                    }
                }
                self.shelf.layout(
                    frame,
                    self.scale_percent,
                    &mut self.catalog,
                    self.state.as_deref(),
                );
            }
            Hit::Clear => {
                self.catalog.search = Search::default();
                self.catalog.refilter();
            }
            #[cfg(feature = "networking")]
            Hit::Catalog => return self.shortcut(Shortcut::Opds, frame),
            #[cfg(feature = "networking")]
            Hit::Sync => return self.shortcut(Shortcut::Sync, frame),
            Hit::Statistics => return self.toggle_statistics(),
            Hit::Search => self.catalog.search.focus(),
            Hit::Sort => self.catalog.cycle(),
            Hit::All => self.catalog.clear_filters(),
            Hit::Continue | Hit::Favourites | Hit::Finished => {
                let cat = &mut self.catalog;
                cat.favourites_only = false;
                cat.finished_only = false;
                cat.continue_only = false;
                cat.set_collection(None);
                match hit {
                    Hit::Continue => cat.toggle_continue(),
                    Hit::Favourites => cat.toggle_filter(Mark::Favourite),
                    _ => cat.toggle_filter(Mark::Finished),
                }
            }
            Hit::Open(i) | Hit::Info(i) | Hit::Inspect(i) => {
                if !self.catalog.focus_row(i) {
                    return Change::None;
                }
                if hit == Hit::Open(i) {
                    return self.select(frame);
                }
                if hit == Hit::Info(i) {
                    self.shelf.show(Some(Panel::Details));
                }
            }
            Hit::ReadSelected => return self.select(frame),
            Hit::ToggleFavourite => self.catalog.toggle_mark(Mark::Favourite, frame),
            Hit::ToggleFinished => self.catalog.toggle_mark(Mark::Finished, frame),
            Hit::Details if self.catalog.selected().is_none() => return Change::None,
            Hit::Details => self.shelf.show(Some(Panel::Details)),
            Hit::Collections => self.shelf.show(Some(Panel::Collections { assign: false })),
            Hit::Options => self.shelf.show(Some(Panel::Options)),
            Hit::Devices => return self.show_exchange(),
        }
        Change::Redraw
    }

    pub(super) fn shelf_move(&mut self, command: Command) -> Change {
        let cols = self.shelf.columns;
        let (input, count) = match command {
            Command::Turn(i) => {
                self.catalog.turn_page(i);
                return Change::Redraw;
            }
            Command::Left | Command::Right if self.shelf.list => {
                self.catalog.turn_page(if command == Command::Left {
                    Input::Previous
                } else {
                    Input::Next
                });
                return Change::Redraw;
            }
            Command::Left => (Input::Previous, 1),
            Command::Right => (Input::Next, 1),
            Command::Up => (Input::Previous, cols),
            Command::Down => (Input::Next, cols),
            _ => return Change::None,
        };
        for _ in 0..count {
            self.catalog.step(input);
        }
        Change::Redraw
    }
}
