//! Manual BookOrbit overlay. Keep the reading session paused from the first
//! tap through review, confirmation and acknowledgement of the restored page.
mod network;
mod profile;
mod ui;
use crate::{
    Event,
    filesystem::touch_ui::canvas::{Canvas, Rect},
};
use alloc::{format, vec};
use network::{Reply, Task};
use sinopia_core::{
    Frame, ReadingPosition, TextError,
    controls::{Change, Command},
    touch::{Direction, Gesture},
};
use sinopia_kosync::{
    Comparison,
    manual::{Anchor, Pending},
};
use sinopia_reader::opds::{
    browse::{Page as FeedPage, Trail},
    catalog::{Entry, ROOT},
};
use std::{
    path::PathBuf,
    prelude::v1::*,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

pub(crate) const BUTTON: Rect = Rect(501, 34, 233, 88);
const ROWS: usize = 6;
type Notify = Arc<dyn Fn() + Send + Sync>;

enum Page {
    Closed,
    Home,
    Account,
    Edit(usize, String, bool),
    Waiting,
    Feed,
    Download(usize),
    Review(Box<Pending>),
    Confirm(Box<Pending>, bool),
    Status(&'static str),
}

struct Job {
    rx: mpsc::Receiver<Result<Reply, &'static str>>,
    cancel: Arc<AtomicBool>,
    publishing: bool,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

pub(crate) struct Orbit {
    page: Page,
    pub books: PathBuf,
    pub path: Option<PathBuf>,
    fields: [String; 5],
    private: Option<PathBuf>,
    entries: Vec<Entry>,
    offset: usize,
    history: Trail,
    job: Option<Job>,
    notify: Notify,
    pub downloaded: Option<PathBuf>,
    pub restore: Option<ReadingPosition>,
}

impl Orbit {
    pub fn new(books: PathBuf, private: Option<PathBuf>, notify: Notify) -> Self {
        let fields = private
            .as_ref()
            .and_then(|dir| profile::load(dir))
            .unwrap_or_default();
        Self {
            page: Page::Closed,
            books,
            path: None,
            fields,
            private,
            entries: vec![],
            offset: 0,
            history: Trail::default(),
            job: None,
            notify,
            downloaded: None,
            restore: None,
        }
    }
    pub fn active(&self) -> bool {
        !matches!(self.page, Page::Closed)
    }
    pub fn open(&mut self) {
        self.entries = Vec::new();
        self.history = Trail::default();
        self.page = Page::Home;
    }
    pub fn failed(&mut self, message: &'static str) {
        self.page = Page::Status(message);
    }
    pub fn cancel(&self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::Release);
        }
    }
    fn feed_page(&self) -> FeedPage<ROWS> {
        FeedPage::new(self.entries.len(), self.offset)
    }
    fn enter(&mut self, path: String, row: usize) {
        if self.history.enter(&path, row).is_err() {
            self.failed("Cannot open catalog section.");
            return;
        }
        self.start(Task::Feed(path), None);
    }
    fn start(&mut self, task: Task, anchor: Option<Anchor>) {
        self.entries = Vec::new();
        if !matches!(task, Task::Feed(_)) {
            self.history = Trail::default();
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let notify = self.notify.clone();
        let fields = self.fields.clone();
        let book = self.path.clone().zip(anchor);
        let flag = cancel.clone();
        let publishing = matches!(task, Task::Confirm(_, true));
        if std::thread::Builder::new()
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    network::run(task, fields, book, &flag)
                }))
                .unwrap_or(Err("Transfer stopped."));
                if tx.send(result).is_ok() {
                    notify();
                }
            })
            .is_err()
        {
            self.failed("Could not start transfer.");
            return;
        }
        self.job = Some(Job {
            rx,
            cancel,
            publishing,
        });
        self.page = Page::Waiting;
    }
    fn complete(&mut self) {
        let Some(job) = self.job.take() else {
            return;
        };
        let result = job.rx.try_recv().unwrap_or(Err("Transfer stopped."));
        self.page = match result {
            Ok(Reply::Downloaded(path)) => {
                self.downloaded = Some(path);
                Page::Closed
            }
            _ if job.cancel.load(Ordering::Acquire) => Page::Status(if job.publishing {
                "Update interrupted. Check progress again."
            } else {
                "Transfer cancelled."
            }),
            Ok(Reply::Restore(position)) => {
                self.restore = Some(position);
                Page::Closed
            }
            Ok(Reply::Review(review)) => Page::Review(review),
            Ok(Reply::Feed(entries)) => {
                self.entries = entries;
                self.offset = self.history.page::<ROWS>(self.entries.len()).start;
                Page::Feed
            }
            Ok(Reply::Status(message)) | Err(message) => Page::Status(message),
        };
    }

    pub fn input(&mut self, event: Event, frame: &Frame, anchor: Option<Anchor>) -> Change {
        use ui::Action::*;
        let point = |x: u16, y: u16| {
            (
                usize::from(x) * 1200 / frame.width(),
                usize::from(y) * 1600 / frame.height(),
            )
        };
        if !self.active() {
            match event {
                Event::Touch(Gesture::Tap(x, y)) if anchor.is_none() => {
                    let (x, y) = point(x, y);
                    if !BUTTON.contains(x, y) {
                        return Change::None;
                    }
                }
                Event::Touch(Gesture::Hold(x, y)) => {
                    let (x, y) = point(x, y);
                    if y < 1400 || (x >= 200 && (x < 1000 || anchor.is_none())) {
                        return Change::None;
                    }
                    if x < 200 {
                        self.page = Page::Account;
                        return Change::Opened;
                    }
                    if self.sync_ready() {
                        self.start(Task::Review, anchor);
                        return Change::Opened;
                    }
                }
                _ => return Change::None,
            }
            self.open();
            return Change::Opened;
        }
        let action = match event {
            Event::Network => {
                self.complete();
                return self.change();
            }
            Event::Touch(Gesture::Swipe(Direction::Up)) if matches!(self.page, Page::Feed) => Next,
            Event::Touch(Gesture::Swipe(Direction::Down)) if matches!(self.page, Page::Feed) => {
                Previous
            }
            Event::Command(Command::Back) | Event::Touch(Gesture::Swipe(Direction::Right)) => Back,
            Event::Touch(Gesture::Tap(x, y)) => {
                let (x, y) = point(x, y);
                let Some(action) = self
                    .controls()
                    .into_iter()
                    .find(|(r, _, _)| r.contains(x, y))
                    .map(|(_, _, a)| a)
                else {
                    return Change::None;
                };
                action
            }
            _ => return Change::None,
        };
        match action {
            Back => match core::mem::replace(&mut self.page, Page::Closed) {
                Page::Home => self.entries.clear(),
                Page::Waiting => {
                    self.cancel();
                    self.page = Page::Waiting;
                }
                Page::Edit(..) => self.page = Page::Account,
                Page::Download(_) => self.page = Page::Feed,
                Page::Feed => match self.history.back() {
                    Ok(Some(path)) => self.start(Task::Feed(path), None),
                    Ok(None) => self.open(),
                    Err(_) => self.failed("Cannot reopen section."),
                },
                Page::Confirm(p, _) => self.page = Page::Review(p),
                _ => self.open(),
            },
            Account => self.page = Page::Account,
            Field(i) => self.page = Page::Edit(i, self.fields[i].clone(), false),
            Key(k) => {
                if let Page::Edit(_, s, _) = &mut self.page
                    && s.len() < 192
                {
                    s.push(k);
                }
            }
            Delete => {
                if let Page::Edit(_, s, _) = &mut self.page {
                    s.pop();
                }
            }
            Clear => {
                if let Page::Edit(_, s, _) = &mut self.page {
                    s.clear();
                }
            }
            Shift => {
                if let Page::Edit(_, _, shift) = &mut self.page {
                    *shift = !*shift;
                }
            }
            Done => {
                if let Page::Edit(i, s, _) = core::mem::replace(&mut self.page, Page::Account) {
                    // Re-enter secrets when changing the endpoint or username.
                    if self.fields[i] != s {
                        if i == 0 || i == 1 {
                            self.fields[2].clear();
                        }
                        if i == 0 || i == 3 {
                            self.fields[4].clear();
                        }
                        self.fields[i] = s;
                    }
                }
            }
            Remember => {
                self.page = Page::Status(
                    if self
                        .private
                        .as_ref()
                        .is_some_and(|dir| profile::save(dir, &self.fields).is_ok())
                    {
                        "Accounts saved in private Kindle storage."
                    } else {
                        "Could not save accounts."
                    },
                )
            }
            Forget => {
                self.fields = Default::default();
                self.page = Page::Status(
                    if self
                        .private
                        .as_ref()
                        .is_none_or(|dir| profile::forget(dir).is_ok())
                    {
                        "Cleared accounts."
                    } else {
                        "Could not remove saved accounts."
                    },
                );
            }
            Test => self.start(Task::Test, None),
            Check => self.start(Task::Review, anchor),
            Catalog => self.enter(ROOT.into(), 0),
            Next | Previous => {
                let page = self.feed_page();
                let Some(start) = (if matches!(action, Next) {
                    page.next()
                } else {
                    page.previous()
                }) else {
                    return Change::None;
                };
                self.offset = start;
            }
            Entry(i) => {
                if self.entries[i].epub {
                    self.page = Page::Download(i)
                } else {
                    let path = core::mem::take(&mut self.entries[i].path);
                    self.enter(path, i)
                }
            }
            Download(i) => self.start(
                Task::Download(self.entries[i].path.clone(), self.books.clone()),
                None,
            ),
            Choose(upload) => {
                if let Page::Review(p) = core::mem::replace(&mut self.page, Page::Home) {
                    self.page = Page::Confirm(p, upload);
                }
            }
            Accept => {
                if let Page::Confirm(p, upload) = core::mem::replace(&mut self.page, Page::Home) {
                    self.start(Task::Confirm(p, upload), anchor);
                }
            }
        }
        self.change()
    }
    fn change(&self) -> Change {
        if self.active() {
            Change::Redraw
        } else {
            Change::Closed
        }
    }
    fn sync_ready(&self) -> bool {
        network::origin(&self.fields[0]).is_some()
            && !self.fields[1].is_empty()
            && !self.fields[2].is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_swipes_stop_at_edges_and_repeat_taps_cannot_download() {
        let mut orbit = Orbit::new(
            PathBuf::new(),
            None,
            Arc::new(|| core::panic!("no transfer")),
        );
        let frame = Frame::new(1200, 1600, 1200 * 1600).unwrap();
        orbit.page = Page::Feed;
        orbit.entries = vec![
            Entry {
                title: "Book".into(),
                author: "Author".into(),
                path: ROOT.into(),
                epub: true
            };
            ROWS + 1
        ];
        let swipe = |d| Event::Touch(Gesture::Swipe(d));
        assert_eq!(
            orbit.input(swipe(Direction::Up), &frame, None),
            Change::Redraw
        );
        assert_eq!(orbit.offset, ROWS);
        assert_eq!(
            orbit.input(swipe(Direction::Up), &frame, None),
            Change::None
        );
        orbit.input(swipe(Direction::Down), &frame, None);
        for i in 0..ROWS {
            let (rect, _, _) = orbit
                .controls()
                .into_iter()
                .find(|(_, _, action)| matches!(action,ui::Action::Entry(n) if *n == i))
                .unwrap();
            let tap = Event::Touch(Gesture::Tap(600, (rect.1 + rect.3 - 1) as u16));
            orbit.input(tap, &frame, None);
            assert!(matches!(orbit.page, Page::Download(n) if n == i));
            assert_eq!(orbit.input(tap, &frame, None), Change::None);
            assert!(orbit.job.is_none());
            orbit.input(Event::Command(Command::Back), &frame, None);
        }
    }

    #[test]
    fn sleep_cancels_late_restore_and_never_replays_a_possible_upload() {
        for publishing in [true, false] {
            let mut orbit = Orbit::new(PathBuf::new(), None, Arc::new(|| core::panic!("no retry")));
            let (tx, rx) = mpsc::sync_channel(1);
            orbit.job = Some(Job {
                rx,
                cancel: Arc::new(AtomicBool::new(false)),
                publishing,
            });
            orbit.page = Page::Waiting;
            orbit.cancel();
            assert!(
                tx.send(Ok(Reply::Restore(ReadingPosition {
                    chapter: Some(1),
                    byte_offset: 3
                })))
                .is_ok()
            );
            orbit.complete();
            assert!(orbit.restore.is_none() && orbit.job.is_none());
            let Page::Status(msg) = orbit.page else {
                core::panic!()
            };
            assert_eq!(msg.contains("Check progress"), publishing);
        }
    }

    #[test]
    fn both_account_types_stay_masked_and_credentials_do_not_follow_a_server_change() {
        let mut orbit = Orbit::new(
            PathBuf::new(),
            None,
            Arc::new(|| core::panic!("no connection")),
        );
        orbit.fields = ["a.b.ts.net", "user", "secret", "catalog", "private"].map(String::from);
        let frame = Frame::new(1200, 1600, 1200 * 1600).unwrap();
        let tap = |x, y| Event::Touch(Gesture::Tap(x, y));
        assert_eq!(orbit.input(tap(600, 80), &frame, None), Change::Opened);
        orbit.input(tap(500, 720), &frame, None);
        assert!(matches!(orbit.page, Page::Account));
        assert!(
            orbit
                .controls()
                .iter()
                .all(|(_, s, _)| !s.contains("secret") && !s.contains("private"))
        );
        for event in [tap(500, 345), tap(1030, 1280), tap(85, 770), tap(500, 1435)] {
            orbit.input(event, &frame, None);
        }
        assert_eq!(orbit.fields, ["q", "user", "", "catalog", ""]);
    }
}
