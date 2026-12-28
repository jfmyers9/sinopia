//! Browsing shows local snapshots only. Retry and dismissal pass the
//! originally displayed edit to Handoff, never just the current row index.
use super::*;
use crate::handoff::{Handoff, Pending};
use sinopia_core::BookId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::library::shelf) enum Choice {
    Inspect(usize),
    Open,
    Review,
    Retry,
    Locate,
    RetryAll,
    Forget,
    ConfirmForget,
    Stop,
}

struct Item {
    id: BookId,
    edit: Option<Pending>,
    title: String,
    reason: Option<&'static str>,
    in_library: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    List,
    Book(usize),
    Forget(usize),
    Running,
}

pub(super) struct Panel {
    items: Vec<Item>,
    view: View,
    report: Option<String>,
}

impl Exchange {
    pub(in crate::library) fn showing_pending(&self) -> bool {
        matches!(self.page, Page::Pending(_))
    }
}

impl Panel {
    fn load(handoff: &Handoff, catalog: &Catalog) -> std::result::Result<Self, &'static str> {
        let ids = handoff.pending_books();
        let mut items = Vec::new();
        items
            .try_reserve_exact(ids.len())
            .map_err(|_| "Cannot list pending positions.")?;
        for &id in ids {
            items.push(Item {
                id,
                edit: handoff.pending_edit(id),
                title: String::new(),
                reason: handoff.retry_reason(id),
                in_library: false,
            });
        }
        items.sort_unstable_by_key(|r| r.id);
        for book in catalog.books() {
            if let Some(id) = book.id
                && let Ok(i) = items.binary_search_by_key(&id, |r| r.id)
            {
                items[i].title = book
                    .title
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(128)
                    .collect();
                items[i].in_library = true;
            }
        }
        for item in &mut items {
            if item.title.is_empty() {
                item.title = format!("Book {}", item.id);
            }
        }
        items.sort_unstable_by(|a, b| a.title.cmp(&b.title).then_with(|| a.id.cmp(&b.id)));
        Ok(Self {
            items,
            view: if handoff.retrying_pending() {
                View::Running
            } else {
                View::List
            },
            report: handoff.retry_status(),
        })
    }
    pub(super) fn back(&mut self) -> bool {
        self.view = match self.view {
            View::List => return false,
            View::Forget(i) => View::Book(i),
            View::Book(_) => View::List,
            View::Running => View::Running,
        };
        true
    }

    pub(super) fn rows(&self) -> Vec<(String, Action)> {
        use Choice::*;
        let mut rows = Vec::new();
        let mut add = |name: &str, c| rows.push((name.to_owned(), Action::ManagePending(c)));
        match self.view {
            View::Running => add("Stop retrying", Stop),
            View::List => {
                if self.items.len() > 1 {
                    add("Retry all pending positions", RetryAll);
                }
                for (i, item) in self.items.iter().enumerate() {
                    add(&format!("{}…", item.title), Inspect(i));
                }
            }
            View::Book(i) => {
                if self.items[i].in_library {
                    add("Retry saved position", Retry);
                    add("Review with server…", Review);
                    add("Open book", Open);
                }
                add("Locate original EPUB and retry…", Locate);
                add("Forget pending upload…", Forget);
            }
            View::Forget(_) => {
                rows.push(("Cancel".into(), Action::Back));
                rows.push((
                    "Forget pending upload".into(),
                    Action::ManagePending(ConfirmForget),
                ));
            }
        }
        if rows.is_empty() {
            rows.push(("Done".into(), Action::Back));
        }
        rows
    }

    pub(super) fn lines(&self, focus: usize) -> [String; 4] {
        let item = match self.view {
            View::List => focus
                .checked_sub(usize::from(self.items.len() > 1))
                .and_then(|i| self.items.get(i)),
            View::Book(i) | View::Forget(i) => self.items.get(i),
            View::Running => None,
        };
        let reason = item.map_or("Only verified positions will be sent.", |row| {
            row.reason.unwrap_or(if !row.in_library {
                "Outside library · locate original EPUB"
            } else if row.edit.is_none() {
                "Reopen book to check the save."
            } else {
                "Saved on this Mac"
            })
        });
        let title = item.map_or_else(
            || format!("{} pending", self.items.len()),
            |row| row.title.clone(),
        );
        let heading = "KOReader · Pending sync".to_owned();
        match self.view {
            View::Running => [
                heading,
                "Checking saved positions".into(),
                "Unverified changes stay pending.".into(),
                self.report.clone().unwrap_or_default(),
            ],
            View::Forget(_) => [
                "Forget this upload?".into(),
                title,
                "Your Mac position will be kept.".into(),
                "No change will be sent to the server.".into(),
            ],
            View::Book(i) => {
                let detail = self.items[i]
                    .edit
                    .as_ref()
                    .map(|e| {
                        format!(
                            "Chapter {} · byte {}",
                            e.at.chapter.map_or(1, |i| i.saturating_add(1)),
                            e.at.byte_offset
                        )
                    })
                    .unwrap_or_default();
                [heading, title, detail, reason.into()]
            }
            View::List if self.items.is_empty() => [
                heading,
                "No pending positions".into(),
                String::new(),
                self.report.clone().unwrap_or_default(),
            ],
            View::List => [
                heading,
                title,
                reason.into(),
                self.report
                    .clone()
                    .unwrap_or_else(|| "Select a book for sync options.".into()),
            ],
        }
    }
}

// A single in-memory pass on explicit retry. The worker checks each path
// against the saved edition before opening it or contacting the server.
fn candidates(
    catalog: &Catalog,
    edits: &[Pending],
) -> std::result::Result<Vec<(BookId, PathBuf)>, &'static str> {
    let mut result = Vec::new();
    let mut budget = 16usize << 20;
    let limit = "Too many paths. Retry one book.";
    for book in catalog.books() {
        let Some(id) = book.id else { continue };
        if edits.binary_search_by_key(&id, |edit| edit.book).is_err() {
            continue;
        }
        for path in &book.locations {
            let len = path.as_os_str().len();
            if len > 8192 || result.len() >= 16_384 {
                return Err(limit);
            }
            budget = budget.checked_sub(len).ok_or(limit)?;
            result
                .try_reserve(1)
                .map_err(|_| "Cannot prepare pending sync.")?;
            result.push((id, path.clone()));
        }
    }
    Ok(result)
}

impl<'a, F: FnMut(&Path, &Frame, u16, Option<BookId>) -> Result<Opened<'a>>> Browser<'a, F> {
    pub(in crate::library) fn open_pending_sync(&mut self) -> Change {
        self.shelf.show(Some(super::Panel::Devices));
        self.shelf.exchange.from_sync = true;
        self.show_pending()
    }

    pub(in crate::library) fn show_pending(&mut self) -> Change {
        let panel = match Panel::load(&self.handoff, &self.catalog) {
            Ok(p) => p,
            Err(message) => return self.exchange_error(message),
        };
        self.shelf.focus = 0;
        let ex = &mut self.shelf.exchange;
        ex.pending_count = panel.items.len();
        ex.page = Page::Pending(panel);
        ex.error = None;
        Change::Redraw
    }

    pub(in crate::library) fn pending_changed(&mut self) {
        let ex = &mut self.shelf.exchange;
        ex.pending_count = self.handoff.pending_books().len();
        if let Page::Pending(panel) = &mut ex.page
            && panel.view == View::Running
        {
            if self.handoff.retrying_pending() {
                panel.report = self.handoff.retry_status();
            } else {
                self.show_pending();
            }
        }
    }

    pub(in crate::library) fn stop_pending(&mut self) -> bool {
        if let Page::Pending(panel) = &self.shelf.exchange.page
            && panel.view == View::Running
        {
            self.handoff.cancel_retry();
            self.shelf.exchange.error = Some("Stopping after the current request…");
            return true;
        }
        false
    }

    pub(super) fn pending_choice(&mut self, choice: Choice, frame: &Frame) -> Change {
        let Page::Pending(panel) = &mut self.shelf.exchange.page else {
            return Change::None;
        };
        match (panel.view, choice) {
            (View::List, Choice::Inspect(i)) if i < panel.items.len() => panel.view = View::Book(i),
            (View::Running, Choice::Stop) => {
                self.stop_pending();
            }
            (View::Book(i), Choice::Open | Choice::Review) => {
                let id = panel.items[i].id;
                let task = if choice == Choice::Open {
                    copies::Task::Open
                } else {
                    copies::Task::Review
                };
                return self.choose_copy(id, task, 0, frame);
            }
            (View::Book(i), Choice::Forget) => panel.view = View::Forget(i),
            (View::Forget(i), Choice::ConfirmForget) => {
                let Some(edit) = panel.items[i].edit.as_ref() else {
                    return self.exchange_error("No saved upload to forget.");
                };
                if let Err(message) = self.handoff.forget_pending(
                    &self.services_config,
                    self.progress_dirs.as_ref(),
                    edit,
                ) {
                    return self.exchange_error(message);
                }
                self.show_pending();
                return self.exchange_error("Upload forgotten. Mac position kept.");
            }
            (View::Book(_), Choice::Locate) => {
                #[cfg(target_os = "macos")]
                if sinopia_appkit::choose_pending_epub() {
                    return Change::Redraw;
                }
                #[cfg(not(target_os = "macos"))]
                match crate::launcher::pick_book() {
                    crate::launcher::Picked::Path(path) => return self.located_pending(path),
                    crate::launcher::Picked::Cancelled => return Change::Redraw,
                    _ => {}
                }
                return self.exchange_error("Could not open the EPUB picker.");
            }
            (View::List, Choice::RetryAll) | (View::Book(_), Choice::Retry) => {
                return self.retry_saved(None);
            }
            _ => return Change::None,
        }
        Change::Redraw
    }

    pub(in crate::library) fn located_pending(&mut self, path: PathBuf) -> Change {
        if let Page::Pending(panel) = &self.shelf.exchange.page
            && matches!(panel.view, View::Book(_))
        {
            return self.retry_saved(Some(path));
        }
        Change::None
    }

    fn retry_saved(&mut self, path: Option<PathBuf>) -> Change {
        let Page::Pending(panel) = &self.shelf.exchange.page else {
            return Change::None;
        };
        let rows = match panel.view {
            View::List => &panel.items[..],
            View::Book(i) => std::slice::from_ref(&panel.items[i]),
            _ => return Change::None,
        };
        let mut edits: Vec<_> = rows.iter().filter_map(|item| item.edit.clone()).collect();
        if edits.is_empty() {
            return self.exchange_error("Reopen the book to check this save.");
        }
        edits.sort_unstable_by_key(|edit| edit.book);
        let paths = if let Some(path) = path {
            vec![(edits[0].book, path)]
        } else {
            match candidates(&self.catalog, &edits) {
                Ok(paths) => paths,
                Err(message) => return self.exchange_error(message),
            }
        };
        match self.handoff.retry_pending(
            &self.services_config,
            self.progress_dirs.as_ref(),
            edits,
            paths,
        ) {
            Ok(()) => self.show_pending(),
            Err(message) => self.exchange_error(message),
        }
    }
}
