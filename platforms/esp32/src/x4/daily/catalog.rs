//! The catalog is opened explicitly from Home and never borrows a sync account.
//! Keep one bounded feed and a short path stack. Pop reloads a parent feed.
use super::{
    Button, Display, Event, Frame, Gesture, Host, Input, Reader, Result, View, connect,
    review::{
        self,
        screen::{Screen, Target},
    },
};
use crate::sdcard::import::Acquisition;
use alloc::{boxed::Box, string::String, vec::Vec};
use sinopia_core::{BookId, Input as Key, touch::Direction};
use sinopia_reader::opds::browse::{Page, Trail};
pub use sinopia_reader::opds::{
    catalog::{DEVICE_EPUB_BYTES, Entry, MAX_FEED_BYTES, ROOT, parse},
    valid_basic_credentials,
};
use std::io;

mod draw;

#[cfg(all(test, not(target_os = "espidf")))]
mod tests;

const ROWS: usize = 5;
const PREV: Target = Target::Row(ROWS);
const NEXT_PAGE: Target = Target::Row(ROWS + 1);

pub enum Reply {
    Feed(Box<connect::Form>, Vec<Entry>),
    Imported,
    Duplicate,
    Failure(Box<connect::Form>, &'static str),
    Stopped,
}

enum Mode {
    Waiting(review::Pending, bool),
    List,
    Confirm(usize),
    Missing(usize),
    Notice(&'static str, Option<BookId>),
    SectionError,
}
pub(super) struct Browser {
    mode: Mode,
    form: Option<Box<connect::Form>>,
    entries: Vec<Entry>,
    history: Trail,
    local: [Option<BookId>; ROWS],
    acquisition: Option<Acquisition>,
    top: usize,
    focus: usize,
    presented: bool,
}
enum Action {
    Idle,
    Redraw,
    Close,
    Get(String, bool),
    Open(BookId),
}

impl Browser {
    pub(super) fn loading(&self) -> bool {
        matches!(self.mode, Mode::Waiting(..))
    }
    fn page(&self) -> Page<ROWS> {
        Page::new(self.entries.len(), self.top)
    }
    fn count(&self) -> usize {
        self.entries.len().saturating_sub(self.top).min(ROWS)
    }
    // Bound card reads to the five visible rows. Moving button focus
    // within a page never scans the shelf or reloads the index.
    fn identify(&mut self, root: &std::path::Path) {
        self.local = [None; ROWS];
        let Some(form) = self.form.as_ref() else {
            return;
        };
        for (slot, item) in self
            .local
            .iter_mut()
            .zip(self.entries.iter().skip(self.top))
        {
            if item.epub {
                *slot = Acquisition::new(form, &item.path).and_then(|key| key.lookup(root));
            }
        }
    }
    fn targets(&self) -> impl Iterator<Item = Target> {
        let list = matches!(self.mode, Mode::List);
        let rows = if list { self.count() } else { 0 };
        let known = matches!(self.mode, Mode::Confirm(i) if self.local[i-self.top].is_some());
        let retry = known || matches!(self.mode, Mode::Missing(_));
        let confirm = matches!(self.mode, Mode::Confirm(_) | Mode::Notice(_, Some(_)));
        (0..rows)
            .map(Target::Row)
            .chain((list && self.page().previous().is_some()).then_some(PREV))
            .chain((list && self.page().next().is_some()).then_some(NEXT_PAGE))
            .chain((!known).then_some(Target::Cancel))
            .chain(confirm.then_some(Target::Confirm))
            .chain(retry.then_some(Target::Reader))
            .chain(known.then_some(Target::Cancel))
    }
    pub(super) fn present(
        &mut self,
        frame: &mut Frame,
        panel: &mut impl Display<Error = io::Error>,
    ) -> Result<()> {
        self.presented = false;
        let current = self.targets().nth(self.focus).unwrap_or(Target::Cancel);
        let mut screen = Screen::new(frame, "Catalog")?;
        match self.mode {
            Mode::Waiting(_, download) => {
                screen.center(
                    270,
                    32,
                    if download {
                        "Downloading book…"
                    } else {
                        "Loading catalog…"
                    },
                )?;
                screen.button(Target::Dismiss, "Cancel", true)?;
            }
            Mode::SectionError => {
                screen.center(270, 29, "Cannot open section")?;
                screen.button(Target::Cancel, "Home", true)?;
            }
            Mode::Notice(message, id) => {
                screen.center(270, 29, message)?;
                if id.is_some() {
                    screen.button(Target::Confirm, "Open", current == Target::Confirm)?;
                } else {
                    screen.center(338, 25, "Check Library for this book.")?;
                }
                screen.button(Target::Cancel, "Home", current == Target::Cancel)?;
            }
            Mode::List => self.draw_list(&mut screen, current)?,
            Mode::Confirm(i) | Mode::Missing(i) => self.draw_book(&mut screen, current, i)?,
        }
        panel.present(frame)?;
        self.presented = true;
        Ok(())
    }
    fn input(&mut self, event: Event) -> Action {
        if !self.presented {
            return Action::Idle;
        }
        let target = match event {
            Event::Touch(Gesture::Tap(x, y)) => self.targets().find(|&target| {
                if matches!(self.mode, Mode::List | Mode::Confirm(_) | Mode::Missing(_)) {
                    self.area(target).contains(x, y)
                } else {
                    target.contains(x, y)
                }
            }),
            Event::Touch(Gesture::Swipe(Direction::Left))
                if self.targets().any(|t| t == NEXT_PAGE) =>
            {
                Some(NEXT_PAGE)
            }
            Event::Touch(Gesture::Swipe(Direction::Right)) if self.targets().any(|t| t == PREV) => {
                Some(PREV)
            }
            Event::Button(Button::HoldMiddle) => Some(Target::Cancel),
            Event::Button(Button::Middle) => self.targets().nth(self.focus),
            Event::Button(Button::Page(key)) => {
                let len = self.targets().count();
                let next = match key {
                    Key::Previous => self.focus.saturating_sub(1),
                    Key::Next => (self.focus + 1).min(len - 1),
                };
                if next == self.focus {
                    return Action::Idle;
                }
                self.focus = next;
                return Action::Redraw;
            }
            _ => None,
        };
        match (&self.mode, target) {
            (Mode::List, Some(PREV)) => self.top = self.page().previous().unwrap(),
            (Mode::List, Some(NEXT_PAGE)) => self.top = self.page().next().unwrap(),
            (Mode::List, Some(Target::Row(row))) => {
                let i = self.top + row;
                if self.entries[i].epub {
                    self.mode = Mode::Confirm(i);
                } else {
                    let path = core::mem::take(&mut self.entries[i].path);
                    self.entries = Vec::new();
                    if self.history.enter(&path, i).is_err() {
                        self.mode = Mode::SectionError;
                        self.focus = 0;
                        return Action::Redraw;
                    }
                    return Action::Get(path, false);
                }
            }
            (Mode::Notice(_, Some(id)), Some(Target::Confirm)) => return Action::Open(*id),
            (Mode::Confirm(i), Some(Target::Confirm)) if self.local[*i - self.top].is_some() => {
                return Action::Open(self.local[*i - self.top].unwrap());
            }
            (Mode::Confirm(i), Some(Target::Confirm | Target::Reader))
            | (Mode::Missing(i), Some(Target::Reader)) => {
                return Action::Get(core::mem::take(&mut self.entries[*i].path), true);
            }
            (Mode::Confirm(i) | Mode::Missing(i), Some(Target::Cancel)) => {
                self.focus = *i - self.top;
                self.mode = Mode::List;
                return Action::Redraw;
            }
            (Mode::List, Some(Target::Cancel)) => {
                if !self.history.has_parent() {
                    return Action::Close;
                }
                self.entries = Vec::new();
                match self.history.back() {
                    Ok(Some(path)) => return Action::Get(path, false),
                    Ok(None) => return Action::Close,
                    Err(_) => self.mode = Mode::SectionError,
                }
            }
            (_, Some(Target::Cancel)) => return Action::Close,
            _ => return Action::Idle,
        }
        self.focus = 0;
        Action::Redraw
    }
}

impl Reader<'_> {
    pub(super) fn browse(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        event: Event,
    ) -> Result<bool> {
        let overlay = self.overlay.as_mut().ok_or("missing catalog setup")?;
        let mut history = Trail::default();
        history.enter(ROOT, 0).map_err(|_| "cannot open catalog")?;
        let view = View::Catalog(Box::new(Browser {
            mode: Mode::List,
            form: None,
            entries: Vec::new(),
            history,
            local: [None; ROWS],
            acquisition: None,
            top: 0,
            focus: 0,
            presented: false,
        }));
        let View::Setup(form) = core::mem::replace(&mut overlay.view, view) else {
            return Err("missing form".into());
        };
        let View::Catalog(browser) = &mut overlay.view else {
            unreachable!()
        };
        browser.form = Some(form);
        self.fetch_catalog(panel, host, event, ROOT.into(), false)
    }

    fn fetch_catalog(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        event: Event,
        path: String,
        epub: bool,
    ) -> Result<bool> {
        let overlay = self.overlay.as_mut().ok_or("missing catalog")?;
        let View::Catalog(browser) = &mut overlay.view else {
            unreachable!()
        };
        browser.acquisition = if epub {
            browser
                .form
                .as_ref()
                .and_then(|form| Acquisition::new(form, &path))
        } else {
            None
        };
        browser.entries = Vec::new();
        browser.focus = 0;
        browser.top = 0;
        browser.mode = Mode::Waiting(review::Pending::new(None, event), epub);
        browser.present(&mut overlay.frame, panel)?;
        let worker = host.reviewer().ok_or("missing catalog worker")?;
        if worker
            .start_catalog(
                browser.form.take().ok_or("missing catalog account")?,
                path,
                epub,
                self.root,
            )
            .is_err()
        {
            worker.cancel();
            return self.show(panel, host, View::Result(super::Outcome::Busy));
        }
        Ok(false)
    }

    pub(super) fn catalog_step(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        input: Input,
        host: &mut impl Host,
    ) -> Result<bool> {
        let Input::Reader(event) = input else {
            return Ok(false);
        };
        let overlay = self.overlay.as_mut().ok_or("missing catalog")?;
        let View::Catalog(browser) = &mut overlay.view else {
            unreachable!()
        };
        if let Mode::Waiting(job, _) = &mut browser.mode {
            let worker = host.reviewer().ok_or("missing catalog worker")?;
            if event == Event::Poll {
                let Some(result) = worker.poll_catalog() else {
                    if job.update(&mut overlay.frame, worker)? {
                        if job.login_visible {
                            panel.present(&overlay.frame)?;
                        } else {
                            browser.present(&mut overlay.frame, panel)?;
                        }
                    }
                    return Ok(false);
                };
                match result {
                    Reply::Failure(mut form, message) => {
                        form.message = Some(message);
                        return self.show(panel, host, View::Setup(form));
                    }
                    Reply::Stopped => {
                        return self.show(panel, host, View::Result(super::Outcome::Unavailable));
                    }
                    Reply::Feed(mut form, _) if form.mode == connect::Mode::Account => {
                        form.message = Some("Catalog available.");
                        return self.show(panel, host, View::Setup(form));
                    }
                    Reply::Feed(form, entries) => {
                        if form.mode == connect::Mode::Run {
                            super::device::promote(
                                self.root,
                                worker.profile_device(),
                                form.fields().0,
                            );
                        }
                        browser.form = Some(form);
                        let page = browser.history.page::<ROWS>(entries.len());
                        browser.top = page.start;
                        browser.focus = page.focus;
                        browser.entries = entries;
                        browser.identify(self.root);
                        browser.mode = Mode::List;
                    }
                    Reply::Imported | Reply::Duplicate => {
                        self.app
                            .session
                            .refresh_shelf(&mut self.app.frame, &super::LABELS)?;
                        browser.mode = Mode::Notice(
                            if matches!(result, Reply::Imported) {
                                "Added to Library"
                            } else {
                                "Already downloaded"
                            },
                            browser
                                .acquisition
                                .take()
                                .and_then(|key| key.lookup(self.root)),
                        );
                    }
                }
                return self.redraw(panel);
            }
            if job.should_cancel(&overlay.frame, event) {
                worker.cancel();
                return self.home(panel, host);
            }
            return Ok(false);
        }
        let old_top = browser.top;
        match browser.input(event) {
            Action::Idle => Ok(false),
            Action::Redraw => {
                if browser.top != old_top {
                    browser.identify(self.root);
                }
                self.redraw(panel)
            }
            Action::Open(id) => {
                if self
                    .app
                    .session
                    .open_download(id, &mut overlay.frame, panel, self.battery)?
                {
                    core::mem::swap(&mut self.app.frame, &mut overlay.frame);
                    self.app.state = super::State::Awake;
                    self.overlay = None;
                    return Ok(false);
                }
                browser.focus = 0;
                if let Mode::Confirm(i) = browser.mode {
                    browser.local[i - browser.top] = None;
                    browser.mode = Mode::Missing(i);
                } else {
                    browser.mode = Mode::Notice("Local copy unavailable", None);
                }
                self.redraw(panel)
            }
            Action::Close => self.home(panel, host),
            Action::Get(path, epub) => self.fetch_catalog(panel, host, event, path, epub),
        }
    }
}
