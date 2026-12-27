//! Local writes belong to a specific book and the revision observed on open.
//! Retries never dispatch navigation, statistics or handoff events.
use super::*;
use crate::window::Departure;
use std::{io::ErrorKind, time::Duration};

pub(crate) trait DesktopStore: ProgressStore {
    fn commit(
        &mut self,
        book: BookId,
        _expected: Option<ReadingPosition>,
        at: ReadingPosition,
    ) -> io::Result<()>
    where
        Self::Error: Display,
    {
        self.save(book, at)
            .map_err(|err| io::Error::other(err.to_string()))
    }
    fn journal(&self) -> Option<&Path> {
        None
    }
}

#[cfg(test)]
impl DesktopStore for sinopia_storage::MemoryProgressStore {}

impl DesktopStore for FileProgressStore {
    fn commit(
        &mut self,
        book: BookId,
        expected: Option<ReadingPosition>,
        at: ReadingPosition,
    ) -> io::Result<()> {
        self.save_if_unchanged(book, expected, at)
    }
}

impl DesktopStore for LocalProgress {
    fn journal(&self) -> Option<&Path> {
        self.journal.as_deref()
    }

    fn commit(
        &mut self,
        book: BookId,
        expected: Option<ReadingPosition>,
        at: ReadingPosition,
    ) -> io::Result<()> {
        self.save_if_unchanged(book, expected, at)
    }
}

impl LocalProgress {
    pub(crate) fn save_if_unchanged(
        &mut self,
        book: BookId,
        expected: Option<ReadingPosition>,
        at: ReadingPosition,
    ) -> io::Result<()> {
        // A legacy Rustle anchor is read-only. The first Sinopia write must
        // still expect an empty destination, even after a failed migration.
        let expected = if let Some(previous) = &self.previous
            && self.current.load_checked(book)?.is_none()
        {
            if previous.load_checked(book)? != expected {
                return Err(ErrorKind::AlreadyExists.into());
            }
            None
        } else {
            expected
        };
        self.current.save_if_unchanged(book, expected, at)
    }
}

const UNREADABLE: &str = "Cannot read saved position · R to retry";
const CHANGED: &str = "Position unsaved · Save changed elsewhere";
const INVALID: &str = "Position unsaved · Check damaged save";
const FAILED: &str = "Position unsaved · R to retry";
const CHOICES: [&str; 3] = ["Retry save", "Keep reading", "Leave without saving"];

#[derive(Default)]
pub(super) struct Recovery {
    expected: Option<ReadingPosition>,
    pub(super) dirty: bool,
    pub(super) issue: Option<&'static str>,
    pub(super) retry_at: Option<Instant>,
    retries: usize,
    noted: Option<ReadingPosition>,
    pub(super) prompt: Option<Departure>,
    focus: usize,
    retry_failed: bool,
    ready: Option<Departure>,
    discard: bool,
}

impl Recovery {
    pub(super) fn open<S: DesktopStore<Error: Display>>(
        screen: &mut ReaderScreen<'_>,
        store: Option<&S>,
        explicit: bool,
        epub_resume: Option<ReadingPosition>,
    ) -> Result<Self, sinopia_core::EpubError> {
        let mut state = Self::default();
        let Some(store) = store else { return Ok(state) };
        let book = screen.reader().book_id();
        let saved = match store.load(book) {
            Ok(position) => position,
            Err(error) => {
                eprintln!("sinopia: could not read local progress: {error}");
                state.issue = Some(UNREADABLE);
                state.expected = epub_resume;
                return Ok(state);
            }
        };
        state.expected = saved;
        let note = store.journal().and_then(|root| journal::read(root, book));
        if explicit {
            // A deliberate restart at the old saved position must retire
            // any pending passage even if the file itself needs no write.
            if let Some((base, target)) = note
                && base == saved
            {
                state.noted = Some(target);
            }
            return Ok(state);
        }
        let resume = if screen.reader().is_chapter_layout() {
            if epub_resume.is_some() && epub_resume != saved {
                state.expected = epub_resume;
                state.issue = Some(CHANGED);
            }
            epub_resume.filter(|pos| screen.anchor().chapter == pos.chapter)
        } else {
            saved
        };
        if state.issue.is_none()
            && let Some(root) = store.journal()
            && let Some((base, target)) = note
        {
            if saved != base || saved == Some(target) {
                journal::clear(root, book, base, target);
            } else if screen.restore(target).unwrap_or(false) {
                state.dirty = true;
                state.noted = Some(target);
                return Ok(state);
            }
        }
        // A record can decode correctly but refer to a chapter or byte
        // outside this book. Keep it for inspection instead of replacing
        // it with the first turn from a fallback page.
        if let Some(position) = resume.or(saved)
            && !screen.restore(position)?
        {
            state.expected = None;
            state.issue = Some(UNREADABLE);
        }
        Ok(state)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn accessible(&self) -> crate::window::accessibility::Page {
        let mut page = crate::window::accessibility::Page::overlay(
            "recovery",
            if self.retry_failed {
                "Save failed again"
            } else {
                "Unsaved reading progress"
            },
        );
        if let Some(issue) = self.issue {
            page.text(issue);
        }
        for (i, name) in CHOICES.iter().enumerate() {
            page.choice(*name, i, self.focus);
        }
        page
    }

    pub(super) fn draw(&self, frame: &mut Frame) {
        let _ = sinopia_core::controls::draw_list(
            frame,
            DEFAULT_FONT,
            if self.retry_failed {
                "Save failed again"
            } else {
                "Position unsaved"
            },
            &CHOICES,
            self.focus,
        );
    }

    pub(super) fn take_departure(&mut self) -> Option<Departure> {
        self.ready.take()
    }
}

impl<S: DesktopStore<Error: Display>, F: EventSink> ReadingView<'_, S, F> {
    fn clear_note(&mut self) {
        if let Some(target) = self.recovery.noted.take()
            && let Some(root) = self.store.as_ref().and_then(DesktopStore::journal)
        {
            journal::clear(
                root,
                self.screen.reader().book_id(),
                self.recovery.expected,
                target,
            );
        }
    }

    pub(super) fn retry_save(&mut self) {
        if !self.recovery.dirty || self.recovery.discard {
            return;
        }
        let Some(store) = &mut self.store else {
            self.recovery.dirty = false;
            return;
        };
        let book = self.screen.reader().book_id();
        let target = self.screen.anchor();
        let state = &mut self.recovery;
        state.retry_at = None;
        match store.commit(book, state.expected, target) {
            Ok(()) => {
                let recovered = state.noted.is_some();
                self.clear_note();
                let state = &mut self.recovery;
                state.expected = Some(target);
                state.dirty = false;
                state.retries = 0;
                if state.issue.take().is_some() || recovered {
                    self.tools.message = Some("Position saved");
                }
            }
            Err(error) => {
                eprintln!("sinopia: could not save local progress: {error}");
                state.issue = Some(match error.kind() {
                    ErrorKind::AlreadyExists => CHANGED,
                    ErrorKind::InvalidData => INVALID,
                    _ => {
                        if let Some(delay) = [1, 3].get(state.retries) {
                            state.retry_at = Some((self.now)() + Duration::from_secs(*delay));
                            state.retries += 1;
                        }
                        if state.noted != Some(target)
                            && let Some(root) = store.journal()
                        {
                            match journal::write(root, book, state.expected, target) {
                                Ok(()) => state.noted = Some(target),
                                Err(error) => {
                                    eprintln!("sinopia: cannot record unsaved position: {error}")
                                }
                            }
                        }
                        FAILED
                    }
                });
            }
        }
    }

    pub(super) fn retry_command(&mut self) -> Change {
        if self.recovery.dirty {
            self.recovery.retries = 0;
            self.retry_save();
        } else if self.recovery.issue == Some(UNREADABLE) {
            let book = self.screen.reader().book_id();
            if let Some(store) = &self.store
                && let Ok(saved) = store.load(book)
                && saved.is_none_or(|p| self.screen.restore(p).unwrap_or(false))
            {
                self.recovery.expected = saved;
                self.recovery.issue = None;
                self.tools.clear(&mut self.screen);
                self.tools.message = Some("Position checked");
            }
        } else if self.recovery.issue.is_none() {
            return Change::None;
        }
        Change::Redraw
    }

    pub(super) fn guard_leave(&mut self, why: Departure) -> bool {
        if self.recovery.prompt.is_some() {
            return false;
        }
        self.retry_save();
        if !self.recovery.dirty || self.recovery.discard {
            return true;
        }
        if !self.menu_open() {
            self.overlay_changed(Change::Opened);
        }
        self.recovery.focus = 0;
        self.recovery.retry_failed = false;
        self.recovery.prompt = Some(why);
        false
    }

    pub(super) fn prompt_touch(&mut self, gesture: Gesture, frame: &Frame) -> Change {
        if let Gesture::Tap(x, y) = gesture
            && let Some(row) = touch::list_row(frame, CHOICES.len(), x, y)
        {
            self.recovery.focus = row;
            return self.prompt_command(Command::Select);
        }
        Change::None
    }

    pub(super) fn prompt_command(&mut self, command: Command) -> Change {
        let focus = &mut self.recovery.focus;
        match command {
            Command::Up | Command::Left => {
                *focus = focus.saturating_sub(1);
                return Change::Redraw;
            }
            Command::Down | Command::Right => {
                *focus = (*focus + 1).min(CHOICES.len() - 1);
                return Change::Redraw;
            }
            Command::Back => *focus = 1,
            Command::Select => {}
            _ => return Change::None,
        }
        let choice = *focus;
        if choice == 0 {
            self.retry_save();
            if self.recovery.dirty {
                self.recovery.retry_failed = true;
                return Change::Redraw;
            }
        }
        let departure = self.recovery.prompt.take();
        if !self.menu_open() {
            self.overlay_changed(Change::Closed);
        }
        if choice == 1 {
            return Change::Closed;
        }
        self.recovery.discard = choice == 2;
        if matches!(departure, Some(Departure::Back)) {
            return Change::Exit;
        }
        self.recovery.ready = departure;
        Change::Closed
    }

    pub(super) fn close_recovery(&mut self) {
        if self.recovery.discard {
            self.clear_note();
        } else {
            self.retry_save();
        }
    }

    pub(super) fn cancel_discard(&mut self) {
        self.recovery.discard = false;
    }

    #[cfg(feature = "networking")]
    pub(super) fn rebase_restore(&mut self) {
        if let Some(store) = &self.store
            && let Ok(saved) = store.load(self.screen.reader().book_id())
            && saved.is_none_or(|at| at == self.screen.anchor())
        {
            self.recovery.expected = saved;
        }
    }
}

#[cfg(test)]
mod tests;
