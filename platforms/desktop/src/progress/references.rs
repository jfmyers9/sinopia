//! Index only the current chapter. A reading page never waits for this
//! optional scan. A selected destination is verified against the open book.
use super::{DesktopStore, EventSink, ReadingView, illustration::Illustration};
use sinopia_core::{
    ContentsEntry, Frame, ReadingPosition, Reference, ReferenceKind, TextReader,
    controls::{Change, ReaderScreen},
    toc::TocOverlay,
};
use sinopia_reader::notes::{Action, Panel};
use std::{
    cell::RefCell,
    fmt::Display,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

pub(super) const UNAVAILABLE: &str = "Passage unavailable";
pub(super) const IMAGE_ERROR: &str = "Cannot open this illustration";

struct Scan {
    chapter: usize,
    cancel: Arc<AtomicBool>,
    task: JoinHandle<Option<Vec<Reference>>>,
}

#[derive(Default)]
pub(super) struct Navigation {
    pub path: Option<PathBuf>,
    pending: Option<Scan>,
    chapter: Option<usize>,
    items: Vec<Reference>,
    failed: bool,
    contents: Option<Vec<ContentsEntry>>,
    last_heading: Option<(ReadingPosition, usize)>,
    pub links_open: bool,
    pub image: Option<Illustration>,
    pub note: Option<RefCell<Panel>>,
}

impl Drop for Navigation {
    fn drop(&mut self) {
        if let Some(job) = &self.pending {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl Navigation {
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn advance(&mut self, reader: &TextReader<'_>, toc: &mut TocOverlay) -> bool {
        let (Some(book), Some(chapter)) = (reader.publication(), reader.chapter_index()) else {
            return false;
        };
        if let Some(job) = &self.pending {
            if job.chapter != chapter {
                job.cancel.store(true, Ordering::Relaxed);
            }
            if !job.task.is_finished() {
                return false;
            }
            let job = self.pending.take().unwrap();
            if !job.cancel.load(Ordering::Relaxed) {
                self.set_items(chapter, job.task.join().ok().flatten());
                if self.links_open {
                    toc.close();
                    self.open_links(reader, toc);
                }
                return true;
            }
        }
        if self.chapter == Some(chapter) {
            return false;
        }
        let Some(path) = self.path.clone() else {
            return false;
        };
        let id = book.book_id();
        let limits = book.reference_limits();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        match thread::Builder::new()
            .name("sinopia-references".into())
            .spawn(move || {
                crate::library::reading::chapter_references(&path, id, chapter, limits, || {
                    stop.load(Ordering::Relaxed)
                })
            }) {
            Ok(task) => {
                self.pending = Some(Scan {
                    chapter,
                    task,
                    cancel,
                })
            }
            Err(_) => self.set_items(chapter, None),
        }
        false
    }

    fn set_items(&mut self, chapter: usize, items: Option<Vec<Reference>>) {
        self.failed = items.is_none();
        self.chapter = Some(chapter);
        self.items = items.unwrap_or_default();
    }

    fn entries(&self, reader: &TextReader<'_>) -> &[Reference] {
        if self.chapter == reader.chapter_index() {
            &self.items
        } else {
            &[]
        }
    }

    fn on_page(reader: &TextReader<'_>, item: &Reference) -> bool {
        let page = reader.page_range();
        page.contains(&item.start) || (item.start < page.start && item.end > page.start)
    }

    pub fn notice(&self, reader: &TextReader<'_>) -> Option<&'static str> {
        let mut notice = None;
        for item in self
            .entries(reader)
            .iter()
            .filter(|r| Self::on_page(reader, r))
        {
            if item.kind == ReferenceKind::Image {
                return Some("Illustration   ·   P to view");
            }
            notice = Some("Links on this page   ·   P to view");
        }
        notice
    }

    pub fn render_links(&self, screen: &ReaderScreen<'_>, frame: &mut Frame) -> bool {
        let reader = screen.reader();
        let mut links = Vec::new();
        for item in self.entries(reader) {
            if item.start < item.end && Self::on_page(reader, item) && links.try_reserve(1).is_ok()
            {
                links.push((
                    ReadingPosition {
                        chapter: reader.position().chapter,
                        byte_offset: item.start as u64,
                    },
                    item.end as u64,
                ));
            }
        }
        if links.is_empty() {
            return false;
        }
        screen.render_references(frame, &links);
        true
    }

    pub fn hit(&self, reader: &TextReader<'_>, x: u16, y: u16) -> Option<usize> {
        let entries = self.entries(reader);
        if entries.is_empty() {
            return None;
        }
        let byte = reader.page_range().start + reader.page_byte_at(x, y)?;
        entries
            .iter()
            .enumerate()
            .filter(|(_, r)| (r.start..r.end).contains(&byte))
            .min_by_key(|(_, r)| r.kind != ReferenceKind::Image)
            .map(|(i, _)| i)
    }

    fn active(&self, screen: &ReaderScreen<'_>) -> Option<usize> {
        if let Some((position, index)) = self.last_heading
            && position == screen.anchor()
        {
            return Some(index);
        }
        let chapter = screen.reader().chapter_index()?;
        self.contents
            .as_ref()?
            .iter()
            .position(|e| e.chapter == chapter)
    }

    pub fn contents_unit(&self, index: usize) -> &'static str {
        if self
            .contents
            .as_ref()
            .and_then(|entries| entries.get(index))
            .is_some_and(|entry| !entry.fragment.is_empty())
        {
            "Section"
        } else {
            "Chapter"
        }
    }

    pub fn open_contents(&mut self, screen: &ReaderScreen<'_>, toc: &mut TocOverlay) -> Change {
        self.links_open = false;
        let reader = screen.reader();
        let entries = self.contents.get_or_insert_with(|| {
            reader
                .publication()
                .and_then(|p| p.contents_entries().ok())
                .unwrap_or_default()
        });
        let count = entries.len();
        if count == 0 {
            toc.open(reader)
        } else {
            toc.open_entries(count, self.active(screen).unwrap_or(0))
        }
    }

    pub fn open_links(&mut self, reader: &TextReader<'_>, toc: &mut TocOverlay) -> Change {
        let (Some(book), Some(chapter)) = (reader.publication(), reader.chapter_index()) else {
            return Change::None;
        };
        if self.chapter != Some(chapter) && self.path.is_none() {
            self.set_items(chapter, book.references(chapter).ok());
        }
        self.links_open = true;
        let entries = self.entries(reader);
        let focus = entries
            .iter()
            .position(|r| Self::on_page(reader, r))
            .or_else(|| {
                entries
                    .iter()
                    .position(|r| r.start >= reader.page_range().end)
            })
            .unwrap_or(0);
        toc.open_entries(entries.len(), focus)
    }

    pub fn draw_list(
        &self,
        toc: &TocOverlay,
        screen: &ReaderScreen<'_>,
        frame: &mut Frame,
    ) -> Result<bool, sinopia_core::TextError> {
        if !toc.is_open() {
            return Ok(false);
        }
        let reader = screen.reader();
        if self.links_open {
            let empty = if self.chapter != reader.chapter_index() {
                "Finding links…"
            } else if self.failed {
                "Links unavailable"
            } else {
                "None in this chapter"
            };
            let entries = self.entries(reader);
            // Only the visible rows need labels. Keep raw alt text for the viewer.
            let visible = toc.visible(frame).unwrap_or_default();
            let first = visible.start;
            let labels: Vec<_> = entries[visible]
                .iter()
                .map(|item| {
                    let kind = match item.kind {
                        ReferenceKind::Image => "Image",
                        ReferenceKind::Footnote => "Note",
                        ReferenceKind::Link => "Link",
                    };
                    if item.label.trim().is_empty() {
                        kind.to_owned()
                    } else {
                        format!("{kind} · {}", item.label)
                    }
                })
                .collect();
            return toc.draw_entries(
                reader,
                frame,
                crate::DEFAULT_FONT,
                "Chapter links",
                empty,
                |i| {
                    entries.get(i).map_or((None, false), |item| {
                        (
                            Some(labels[i - first].as_str()),
                            Self::on_page(reader, item),
                        )
                    })
                },
            );
        }
        if let Some(entries) = &self.contents
            && !entries.is_empty()
        {
            let active = self.active(screen);
            return toc.draw_entries(
                reader,
                frame,
                crate::DEFAULT_FONT,
                "Contents",
                "No chapters",
                |i| (entries.get(i).map(|e| e.title.as_str()), active == Some(i)),
            );
        }
        toc.draw(reader, frame, crate::DEFAULT_FONT)
    }
}

impl<S: DesktopStore<Error: Display>, F: EventSink> ReadingView<'_, S, F> {
    pub(super) fn close_list(&mut self) -> Change {
        self.navigation.links_open = false;
        self.toc.close();
        self.overlay_changed(Change::Closed)
    }

    fn go_to_reference(&mut self, position: ReadingPosition) {
        self.go_to_passage(position, None);
        if self.screen.anchor() == position {
            self.tools.show_destination(&mut self.screen);
        }
    }

    pub(super) fn choose_destination(&mut self, index: usize) -> Change {
        if std::mem::take(&mut self.navigation.links_open) {
            return self.follow(index, true);
        }
        let Some(entry) = self
            .navigation
            .contents
            .as_ref()
            .and_then(|entries| entries.get(index))
        else {
            return self.jump_to_chapter(index);
        };
        if entry.fragment.is_empty() {
            return self.jump_to_chapter(entry.chapter);
        }
        let position = self
            .screen
            .reader()
            .publication()
            .and_then(|book| book.fragment_position(entry.chapter, &entry.fragment).ok());
        if let Some(position) = position {
            self.go_to_reference(position);
            if self.screen.anchor() == position {
                self.navigation.last_heading = Some((position, index));
            }
        } else {
            self.tools.message = Some(UNAVAILABLE);
        }
        self.overlay_changed(Change::Closed)
    }

    pub(super) fn follow(&mut self, index: usize, from_list: bool) -> Change {
        let reader = self.screen.reader();
        let item = self.navigation.entries(reader).get(index);
        if let (Some(book), Some(chapter), Some(item)) =
            (reader.publication(), reader.chapter_index(), item)
        {
            if item.kind == ReferenceKind::Image {
                let image = book
                    .reference_image(chapter, item, 4 << 20)
                    .ok()
                    .and_then(|data| {
                        Illustration::new(&data, &item.label, self.screen.scale_percent()).ok()
                    });
                if let Some(image) = image {
                    self.navigation.image = Some(image);
                    return self.overlay_changed(if from_list {
                        Change::Redraw
                    } else {
                        Change::Opened
                    });
                }
                self.tools.message = Some(IMAGE_ERROR);
            } else {
                self.navigation.note = Some(RefCell::new(Panel::open(reader, item)));
                return self.overlay_changed(if from_list {
                    Change::Redraw
                } else {
                    Change::Opened
                });
            }
        } else {
            self.tools.message = Some(UNAVAILABLE);
        }
        if from_list {
            self.overlay_changed(Change::Closed)
        } else {
            Change::Redraw
        }
    }

    pub(super) fn note_action(&mut self, action: Action) -> Change {
        match action {
            Action::Stay => return Change::Redraw,
            Action::Close => (),
            Action::Jump(position) => {
                let previous = self.screen.anchor();
                self.go_to_reference(position);
                if self.screen.anchor() == position && position != previous {
                    self.tools.message = Some("Previous location   ·   [ to return");
                }
            }
        }
        self.navigation.note = None;
        self.overlay_changed(Change::Closed)
    }

    pub(super) fn image_changed(&mut self, change: Change) -> Change {
        if change == Change::Closed {
            self.navigation.image = None;
        }
        self.overlay_changed(change)
    }
}
