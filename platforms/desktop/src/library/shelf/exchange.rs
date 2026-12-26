//! A folder is selected for this panel only. A review holds two bounded
//! snapshots of one book. Only statistics scans the reader's history.
use super::*;
use crate::progress::statistics::Statistics;
use sinopia_core::BookId;
use sinopia_device::annotations::Marks;
use std::{
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    X4,
    Kindle,
    Import,
    Export,
    Statistics,
    Disconnect,
}

struct Folder {
    root: PathBuf,
    local: Option<PathBuf>,
    stats: Option<PathBuf>,
    id: Option<BookId>,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl Folder {
    fn check(&self) -> io::Result<()> {
        let meta = self.root.symlink_metadata()?;
        if !meta.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (meta.dev(), meta.ino()) != self.identity {
                return Err(io::ErrorKind::NotFound.into());
            }
        }
        Ok(())
    }

    fn passages(&self) -> io::Result<Option<(Marks, Marks)>> {
        let (Some(local), Some(id)) = (&self.local, self.id) else {
            return Ok(None);
        };
        let local = Marks::load(local, id)?;
        let reader = Marks::load(&self.root, id)?;
        Ok(Some((local, reader)))
    }
}

struct Review {
    folder: Folder,
    marks: io::Result<Option<(Marks, Marks)>>,
    status: String,
}

impl Review {
    fn open(
        root: PathBuf,
        local: Option<PathBuf>,
        stats: Option<PathBuf>,
        id: Option<BookId>,
    ) -> io::Result<Self> {
        let meta = root.symlink_metadata()?;
        if !meta.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        let root = root.canonicalize()?;
        // A fresh X4 or Kindle can have an empty state directory. Arbitrary
        // offline copies must contain an actual Sinopia data directory.
        let known_name = root.file_name().is_some_and(|name| {
            name.eq_ignore_ascii_case("Sinopia") || name.eq_ignore_ascii_case("state")
        });
        if !known_name
            && !["annotations", "statistics"].iter().any(|name| {
                root.join(name)
                    .symlink_metadata()
                    .is_ok_and(|meta| meta.is_dir())
            })
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if let Some(dir) = &local
            && let Ok(path) = dir.canonicalize()
            && (path.starts_with(&root) || root.starts_with(path))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let folder = Folder {
            root,
            local,
            stats,
            id,
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino()),
        };
        folder.check()?;
        let marks = folder.passages();
        let status = match &marks {
            Err(_) => "Cannot read saved passages.",
            Ok(None) if id.is_none() => "Select an EPUB to copy passages.",
            Ok(None) => "Desktop passage storage is off.",
            Ok(Some((local, reader))) => {
                match (local.additions_from(reader), reader.additions_from(local)) {
                    (Ok(0), Ok(0)) => "No missing passages.",
                    (Ok(_), Ok(_)) => "Deleted passages may return.",
                    _ => "Over 32 passages. Remove some first.",
                }
            }
        };
        Ok(Self {
            folder,
            marks,
            status: status.into(),
        })
    }

    fn copy(&mut self, import: bool) -> io::Result<usize> {
        // A changed source needs a new review. The destination is checked
        // again inside the store immediately before rotating its file.
        let Some((current_local, current_reader)) = self.folder.passages()? else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let Ok(Some((local, reader))) = &mut self.marks else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        if current_local.entries() != local.entries()
            || current_reader.entries() != reader.entries()
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if import {
            local.import_from(reader)
        } else {
            reader.import_from(local)
        }
    }
}

struct Job {
    handle: JoinHandle<io::Result<Review>>,
    cancel: Arc<AtomicBool>,
    message: &'static str,
}
impl Drop for Exchange {
    fn drop(&mut self) {
        if let Some(job) = &self.pending {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Default)]
pub(in crate::library) struct Exchange {
    slot: Option<Action>,
    review: Option<Review>,
    pending: Option<Job>,
    error: Option<&'static str>,
}

impl Exchange {
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    fn start(
        &mut self,
        message: &'static str,
        work: impl FnOnce(&AtomicBool) -> io::Result<Review> + Send + 'static,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        self.error = None;
        match thread::Builder::new()
            .name("reader exchange".into())
            .spawn(move || work(&token))
        {
            Ok(handle) => {
                self.pending = Some(Job {
                    handle,
                    cancel,
                    message,
                })
            }
            Err(_) => self.error = Some("Cannot start reader exchange."),
        }
    }

    pub fn advance(&mut self) -> bool {
        if !self
            .pending
            .as_ref()
            .is_some_and(|j| j.handle.is_finished())
        {
            return false;
        }
        match self.pending.take().unwrap().handle.join() {
            Ok(Ok(review)) => self.review = Some(review),
            Ok(Err(e)) if e.kind() == io::ErrorKind::InvalidInput => {
                self.error = Some("Choose Sinopia (X4) or state (Kindle).");
            }
            _ => self.error = Some("Check the folder and reconnect."),
        }
        true
    }

    pub(super) fn back(&mut self) -> bool {
        if let Some(job) = &mut self.pending {
            job.cancel.store(true, Ordering::Relaxed);
            job.message = "Finishing current file…";
            return true;
        }
        false
    }

    pub(super) fn rows(&self) -> Vec<(String, Action)> {
        use Action::*;
        if self.busy() {
            return vec![];
        }
        let Some(review) = &self.review else {
            return vec![
                ("Choose X4 Pro folder…".into(), X4),
                ("Choose Kindle folder…".into(), Kindle),
            ];
        };
        let mut rows = vec![];
        if let Ok(Some((local, reader))) = &review.marks {
            if let Ok(n @ 1..) = local.additions_from(reader) {
                rows.push((format!("Copy to Desktop · {n}"), Import));
            }
            if let Ok(n @ 1..) = reader.additions_from(local) {
                rows.push((format!("Copy to reader · {n}"), Export));
            }
        }
        rows.push(("Import all reading statistics".into(), Statistics));
        rows.push(("Choose another folder…".into(), Disconnect));
        rows
    }

    pub(super) fn draw(&self, cat: &Catalog, c: &mut Canvas<'_>, x: i32, y: i32, w: i32) {
        let title = cat
            .selected()
            .map_or("No book selected", |b| b.title.as_str());
        let mut info = "Choose the reader’s state folder.".into();
        let mut description = "Close Sinopia on the reader first.";
        let mut status = "X4 Pro uses Sinopia. Kindle uses state.";
        if let Some(review) = &self.review {
            let label = if self.slot == Some(Action::X4) {
                "X4 Pro"
            } else {
                "Kindle"
            };
            info = format!("{label}  ·  {}", review.folder.root.display());
            description = "Bookmarks and highlights for this book";
            status = &review.status;
        }
        c.label(Rect(x, y, w, 21), &info, 14, c.muted);
        c.text(
            Rect(x, y + 22, w, 23),
            title,
            17,
            Face::Strong,
            c.ink,
            false,
        );
        c.label(Rect(x, y + 47, w, 20), description, 13, c.muted);
        let message = self
            .pending
            .as_ref()
            .map(|j| j.message)
            .or(self.error)
            .unwrap_or(status);
        c.label(Rect(x, y + 69, w, 20), message, 13, c.accent);
    }
}

impl<'a, F: FnMut(&Path, &Frame, u16) -> Result<Opened<'a>>> Browser<'a, F> {
    pub(in crate::library) fn review_reader(&mut self, path: &Path) -> Change {
        let exchange = &mut self.shelf.exchange;
        if self.shelf.panel != Some(Panel::Devices)
            || exchange.slot.is_none()
            || exchange.busy()
            || exchange.review.is_some()
        {
            return Change::None;
        }
        let path = path.to_owned();
        let id = self.catalog.selected().and_then(|b| b.id);
        let stats = self.statistics.directory();
        #[cfg(test)]
        let local = self.shelf.cache.progress.clone();
        #[cfg(not(test))]
        let local = crate::progress::progress_dirs().map(|(d, _)| d);
        self.shelf.focus = 0;
        exchange.start("Checking saved passages…", move |_| {
            Review::open(path, local, stats, id)
        });
        Change::Redraw
    }

    pub(super) fn exchange_action(&mut self, action: Action) -> Change {
        let exchange = &mut self.shelf.exchange;
        if exchange.busy() {
            return Change::None;
        }
        self.shelf.focus = 0;
        match action {
            Action::Disconnect => self.shelf.show(Some(Panel::Devices)),
            Action::X4 | Action::Kindle => {
                exchange.slot = Some(action);
                self.shelf.focus = usize::from(action == Action::Kindle);
                #[cfg(target_os = "macos")]
                if !sinopia_appkit::choose_reader_folder() {
                    exchange.error = Some("Cannot open folder picker.");
                }
                #[cfg(not(target_os = "macos"))]
                match (self.pick_folder)() {
                    crate::launcher::Picked::Path(path) => return self.review_reader(&path),
                    crate::launcher::Picked::Cancelled => (),
                    _ => exchange.error = Some("Cannot open folder picker."),
                }
            }
            _ => {
                let Some(mut review) = exchange.review.take() else {
                    return Change::None;
                };
                let slot = if exchange.slot == Some(Action::X4) {
                    "x4-pro"
                } else {
                    "kindle"
                };
                let stats = action == Action::Statistics;
                exchange.start(
                    if stats {
                        "Reading statistics… Back to stop"
                    } else {
                        "Copying saved passages…"
                    },
                    move |cancel| {
                        review.folder.check()?;
                        if stats {
                            let reader = Statistics::new(review.folder.stats.clone());
                            review.status =
                                match reader.import_device(slot, &review.folder.root, cancel) {
                                    Ok(n) => format!("Statistics updated · {n} books"),
                                    Err(e) => match e.kind() {
                                        io::ErrorKind::NotFound => "No reader statistics found.",
                                        io::ErrorKind::Interrupted => "Stopped. Retry to finish.",
                                        io::ErrorKind::Unsupported => {
                                            "Desktop statistics are disabled."
                                        }
                                        _ => "Incomplete import. Check folder.",
                                    }
                                    .into(),
                                };
                        } else {
                            review.status = match review.copy(action == Action::Import) {
                                Ok(n) => format!("Copied {n} saved passages."),
                                Err(_) => {
                                    review.marks = Err(io::ErrorKind::InvalidData.into());
                                    "Copy failed. Reconnect to retry.".into()
                                }
                            };
                        }
                        Ok(review)
                    },
                );
            }
        }
        Change::Redraw
    }
}

#[cfg(test)]
mod devices;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::{EPUB, LibraryDir};
    use sinopia_core::{ReadingPosition, controls::Cause};
    use sinopia_device::{Tools, annotations::Mark};
    use std::{
        fs,
        time::{Duration, Instant},
    };

    fn settle(view: &mut impl WindowView) {
        let start = Instant::now();
        while view.advance() || view.pending_work() {
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn bookmark(offset: u64) -> Mark {
        Mark {
            start: ReadingPosition {
                chapter: Some(0),
                byte_offset: offset,
            },
            end: None,
            excerpt: "Tide".into(),
        }
    }

    #[test]
    fn shelf_reviews_one_title_then_separately_copies_and_imports_activity() {
        let temp = LibraryDir::new();
        let card = tempfile::tempdir().unwrap();
        fs::write(temp.books().join("a.epub"), EPUB).unwrap();
        let frame = Frame::new(320, 400, 128000).unwrap();
        let mut app = temp.browser();
        app.layout_shelf(&frame, 100);
        settle(&mut app);
        let id = app.catalog.selected().unwrap().id.unwrap();
        let local = app.shelf.cache.progress.clone().unwrap();
        Marks::load(&local, id).unwrap().add(bookmark(0)).unwrap();
        let mut mark = bookmark(8);
        mark.end = Some(12);
        Marks::load(card.path(), id)
            .unwrap()
            .add(mark.clone())
            .unwrap();
        let mut tools = Tools::new(Some(card.path()));
        tools.event(id, bookmark(0).start, Cause::Open);
        tools.event(id, mark.start, Cause::Turn);
        tools.event(id, mark.start, Cause::Close);
        assert_eq!(app.shortcut(Shortcut::Devices, &frame), Change::Redraw);
        app.shelf.exchange.slot = Some(Action::X4);
        app.review_reader(card.path());
        settle(&mut app);
        let mut pixels = vec![0; 128000];
        app.paint_shelf(&mut pixels, 320, 0xffffff, 0);
        let hits = app.shelf.hits.borrow();
        assert_eq!(hits.len(), 5);
        assert!(hits.iter().all(|(r, _)| r.1 + r.3 <= 400));
        drop(hits);
        assert_eq!(Marks::load(&local, id).unwrap().entries(), [bookmark(0)]);
        assert_eq!(
            Marks::load(card.path(), id).unwrap().entries(),
            [mark.clone()]
        );
        for action in [
            Action::Import,
            Action::Export,
            Action::Statistics,
            Action::Statistics,
        ] {
            assert!(app.shelf.exchange.rows()[0].1 == action);
            app.command(Command::Select, &frame);
            settle(&mut app);
        }
        let mut scan = app.statistics.overview().unwrap().unwrap();
        while !scan.advance(1).unwrap() {}
        assert_eq!(scan.overview().totals.turns, 1);
        assert_eq!(scan.overview().books, 1);
        for dir in [card.path(), &local] {
            assert_eq!(
                Marks::load(dir, id).unwrap().entries(),
                [bookmark(0), mark.clone()]
            );
        }
        assert_eq!(app.command(Command::Back, &frame), Change::Closed);
        assert!(!app.menu_open());
        assert_eq!(app.catalog.selected().unwrap().id, Some(id));
    }

    #[test]
    fn changed_source_rejects_previously_reviewed_copy() {
        let local = tempfile::tempdir().unwrap();
        let card = tempfile::tempdir().unwrap();
        let id = BookId::for_text("a");
        assert!(
            Review::open(
                card.path().into(),
                Some(local.path().into()),
                None,
                Some(id)
            )
            .is_err()
        );
        let mut saved = Marks::load(card.path(), id).unwrap();
        saved.add(bookmark(0)).unwrap();
        let mut preview = Review::open(
            card.path().into(),
            Some(local.path().into()),
            None,
            Some(id),
        )
        .unwrap();
        saved.add(bookmark(2)).unwrap();
        assert!(preview.copy(true).is_err());
        assert!(!local.path().join("annotations").exists());
        assert!(
            Review::open(card.path().into(), Some(card.path().into()), None, Some(id)).is_err()
        );
    }
}
