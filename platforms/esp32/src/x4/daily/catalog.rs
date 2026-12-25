//! The catalog is opened explicitly from Home and never borrows a sync account.
//! Keep one bounded feed and a short path stack. Pop reloads a parent feed.
use super::{
    Button, Display, Event, Frame, Gesture, Host, Input, Reader, Result, View, connect,
    review::{
        self,
        screen::{Screen, Target},
    },
};
use alloc::{boxed::Box, string::String, vec::Vec};
use sinopia_core::Input as Key;
pub use sinopia_reader::opds::catalog::{Entry, parse};
use std::io;

#[cfg(all(test, not(target_os = "espidf")))]
mod tests;

const ROOT: &str = "/api/v1/opds";
const ROWS: usize = 4;
const DEPTH: usize = 12;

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
    Notice(&'static str),
}
pub(super) struct Browser {
    mode: Mode,
    form: Option<Box<connect::Form>>,
    entries: Vec<Entry>,
    history: Vec<String>,
    top: usize,
    focus: usize,
    presented: bool,
}
enum Action {
    Idle,
    Redraw,
    Close,
    Get(String, bool),
}

impl Browser {
    pub(super) fn loading(&self) -> bool {
        matches!(self.mode, Mode::Waiting(..))
    }
    fn count(&self) -> usize {
        self.entries.len().saturating_sub(self.top).min(ROWS)
    }
    fn targets(&self) -> impl Iterator<Item = Target> {
        let list = matches!(self.mode, Mode::List);
        let rows = if list { self.count() } else { 0 };
        (0..rows)
            .map(Target::Row)
            .chain((list && self.top > 0).then_some(Target::Row(4)))
            .chain((list && self.top + ROWS < self.entries.len()).then_some(Target::Row(5)))
            .chain([Target::Cancel])
            .chain(matches!(self.mode, Mode::Confirm(_)).then_some(Target::Confirm))
    }
    pub(super) fn present(
        &mut self,
        frame: &mut Frame,
        panel: &mut impl Display<Error = io::Error>,
    ) -> Result<()> {
        self.presented = false;
        let current = self.targets().nth(self.focus).unwrap_or(Target::Cancel);
        let mut screen = Screen::new(frame, "OPDS books")?;
        let mut cancel = "Home";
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
                panel.present(frame)?;
                self.presented = true;
                return Ok(());
            }
            Mode::Notice(message) => {
                screen.center(270, 29, message)?;
                screen.center(338, 25, "Open Library to read it.")?;
            }
            Mode::List => {
                if self.entries.is_empty() {
                    screen.center(260, 27, "No books or folders here.")?;
                }
                for (i, item) in self.entries.iter().skip(self.top).take(ROWS).enumerate() {
                    screen.row(
                        i,
                        &item.title,
                        if item.epub { "EPUB" } else { "Open catalog" },
                        current == Target::Row(i),
                    )?;
                }
                if self.top > 0 {
                    screen.button(Target::Row(4), "Previous", current == Target::Row(4))?;
                }
                if self.top + ROWS < self.entries.len() {
                    screen.button(Target::Row(5), "Next", current == Target::Row(5))?;
                }
                if self.history.len() > 1 {
                    cancel = "Back";
                }
            }
            Mode::Confirm(i) => {
                screen.center(156, 30, "Download this book?")?;
                screen.passage(290, &self.entries[i].title)?;
                screen.button(
                    Target::Confirm,
                    "Add to Library",
                    current == Target::Confirm,
                )?;
                cancel = "Cancel";
            }
        }
        screen.button(Target::Cancel, cancel, current == Target::Cancel)?;
        panel.present(frame)?;
        self.presented = true;
        Ok(())
    }
    fn input(&mut self, event: Event) -> Action {
        if !self.presented {
            return Action::Idle;
        }
        let target = match event {
            Event::Touch(Gesture::Tap(x, y)) => self.targets().find(|t| t.contains(x, y)),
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
            (Mode::List, Some(Target::Row(4))) => self.top -= ROWS,
            (Mode::List, Some(Target::Row(5))) => self.top += ROWS,
            (Mode::List, Some(Target::Row(row))) => {
                let i = self.top + row;
                if self.entries[i].epub {
                    self.mode = Mode::Confirm(i);
                } else {
                    let path = core::mem::take(&mut self.entries[i].path);
                    if self.history.len() == DEPTH {
                        self.history.remove(1);
                    }
                    return Action::Get(path, false);
                }
            }
            (Mode::Confirm(i), Some(Target::Confirm)) => {
                return Action::Get(core::mem::take(&mut self.entries[*i].path), true);
            }
            (Mode::Confirm(i), Some(Target::Cancel)) => {
                self.focus = *i - self.top;
                self.mode = Mode::List;
                return Action::Redraw;
            }
            (Mode::List, Some(Target::Cancel)) if self.history.len() > 1 => {
                self.history.pop();
                return Action::Get(self.history.pop().unwrap(), false);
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
        let mut history = Vec::new();
        history.try_reserve_exact(DEPTH)?;
        let view = View::Catalog(Box::new(Browser {
            mode: Mode::List,
            form: None,
            entries: Vec::new(),
            history,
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
        browser.entries = Vec::new();
        if !epub {
            // History preallocates DEPTH entries. Allocate path bytes only
            // after releasing the old feed and fail before starting I/O.
            let mut saved = String::new();
            saved.try_reserve_exact(path.len())?;
            saved.push_str(&path);
            browser.history.push(saved);
        }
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
                    Reply::Feed(form, entries) => {
                        browser.form = Some(form);
                        browser.entries = entries;
                        browser.mode = Mode::List;
                    }
                    Reply::Imported | Reply::Duplicate => {
                        self.app
                            .session
                            .refresh_shelf(&mut self.app.frame, &super::LABELS)?;
                        browser.mode = Mode::Notice(if matches!(result, Reply::Imported) {
                            "Added to Library"
                        } else {
                            "Already downloaded"
                        });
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
        match browser.input(event) {
            Action::Idle => Ok(false),
            Action::Redraw => self.redraw(panel),
            Action::Close => self.home(panel, host),
            Action::Get(path, epub) => self.fetch_catalog(panel, host, event, path, epub),
        }
    }
}
