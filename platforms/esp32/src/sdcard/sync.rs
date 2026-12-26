//! Exact passage changes from a suspended menu on the single-writer card.
use super::{Result, Session, open_chapter, render_screen_with_footer};
use alloc::rc::Rc;
use sinopia_core::{
    Display, Frame, ProgressStore, Publication, ReadingPosition, controls::ReaderScreen,
};
use sinopia_reader::{Effects, Limits};
use sinopia_storage::ReadSeekReader;
use std::fs::File;

enum Destination {
    Chapter(usize),
    Sync(ReadingPosition),
}

impl Session<'_> {
    /// Select the start of a zero-based spine item from a suspended book.
    /// Present even when already at the start (to dismiss the menu). Failure
    /// leaves the caller suspended at the last acknowledged passage.
    pub fn jump_chapter<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        index: usize,
    ) -> Result<()>
    where
        D::Error: core::error::Error + 'static,
    {
        let previous = self.displayed.ok_or("No displayed passage")?;
        self.navigate_to(frame, display, previous, Destination::Chapter(index))
    }

    /// The caller verifies the remote record and file match, suspends reading
    /// and supplies the original book frame. Success resumes reading. On error
    /// keep the review overlay active and reading suspended at the old anchor.
    pub fn restore_sync<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        previous: ReadingPosition,
        target: ReadingPosition,
    ) -> Result<()>
    where
        D::Error: core::error::Error + 'static,
    {
        self.navigate_to(frame, display, previous, Destination::Sync(target))
    }

    fn navigate_to<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        previous: ReadingPosition,
        destination: Destination,
    ) -> Result<()>
    where
        D::Error: core::error::Error + 'static,
    {
        if self.policy.accepts_input()
            || self.library_open()
            || self.tools.active()
            || self.screen.menu_open()
            || self.displayed != Some(previous)
            || self.screen.anchor() != previous
        {
            return Err("Expected the original suspended page".into());
        }

        let target = match destination {
            Destination::Chapter(index) => ReadingPosition {
                chapter: Some(index.try_into()?),
                byte_offset: 0,
            },
            Destination::Sync(position) => position,
        };
        let id = self.reader().book_id();
        let reading_footer = self.reading_footer;
        let battery = self.battery;
        let card = self.card.as_ref().ok_or("No mounted card")?;
        #[cfg(not(target_os = "espidf"))]
        super::check_state_paths(card.root)?;
        // A first page may have no save. A known failed turn may still have
        // the preceding save, and must remain retryable until the move commits.
        let saved = card.progress.load(id)?;
        if self.pending.position != Some(previous)
            && saved.is_some_and(|position| position != previous)
        {
            return Err("Saved position changed".into());
        }

        // Check the small record before opening a second EPUB, allocating a
        // decoder and replaying a possibly long chapter.
        let mut next = self.exact_target(frame, target)?;
        // Confirmed sync always commits its exact byte. Returning to an
        // unchanged chapter start must not create a save or rotate a backup.
        let unchanged = matches!(destination, Destination::Chapter(_)) && previous == target;
        // Render into the existing frame. Keep the original reader intact so
        // rollback needs neither a second frame nor further EPUB reads.
        let mut presented = false;
        let result = (|| -> Result<()> {
            render_screen_with_footer(&mut next, frame, reading_footer, battery)?;
            // A footer alone is not evidence of a readable target.
            let body_height = frame
                .height()
                .saturating_sub(usize::from(self.bottom_inset));
            if frame.pixels()[..body_height * frame.stride()]
                .iter()
                .all(|&byte| byte == 255)
            {
                return Err("Empty page".into());
            }
            display.present(frame)?;
            presented = true;
            if matches!(destination, Destination::Chapter(_)) {
                // The path may now refer to another book. Recheck only the
                // package identity, without decoding or laying out a page.
                drop(self.checked_book()?);
            }
            let card = self.card.as_mut().ok_or("No mounted card")?;
            #[cfg(not(target_os = "espidf"))]
            {
                if !card.root.symlink_metadata()?.is_dir() {
                    return Err("Card unavailable".into());
                }
                super::check_state_paths(card.root)?;
            }
            // A full panel refresh can take seconds on a removable card.
            if card.progress.load(id)? != saved {
                return Err("Saved position changed during refresh".into());
            }
            if !unchanged {
                card.progress.save(id, target)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            // The candidate can hold a live DEFLATE window and the last
            // available file handle. Release both before repainting.
            drop(next);
            render_screen_with_footer(&mut self.screen, frame, reading_footer, battery)?;
            if presented {
                display.present(frame)?;
            }
            return Err(error);
        }

        self.screen = next;
        if !unchanged {
            self.pending.position = None;
        }
        self.acknowledge(previous, Effects::default());
        self.resume_reading();
        Ok(())
    }

    pub(super) fn checked_book(&self) -> Result<Publication<'static>> {
        let path = self.path().ok_or("No mounted book")?;
        #[cfg(not(target_os = "espidf"))]
        if !path.symlink_metadata()?.is_file() {
            return Err("Book unavailable".into());
        }
        let book = Publication::with_limits(
            ReadSeekReader::new(File::open(path)?),
            Limits::embedded().epub,
        )?;
        if book.book_id() != self.reader().book_id() {
            return Err("Book changed".into());
        }
        Ok(book)
    }

    fn exact_target(
        &self,
        frame: &Frame,
        target: ReadingPosition,
    ) -> Result<ReaderScreen<'static>> {
        let chapter = target.chapter.ok_or("Expected an EPUB position")? as usize;
        let offset = usize::try_from(target.byte_offset)?;
        let limits = Limits::embedded().epub;
        if chapter >= self.reader().chapter_count() || offset >= limits.chapter_bytes {
            return Err("Position out of bounds".into());
        }
        let book = Rc::new(self.checked_book()?);
        let settings = self.screen.settings();
        let mut next = if self.bottom_inset != 0 {
            let root = self.card.as_ref().ok_or("No mounted card")?.root;
            super::appearance::open(
                &book,
                frame,
                chapter,
                super::appearance::Preferences::current(self),
                super::appearance::catalog(root),
                self.bottom_inset,
            )?
        } else {
            open_chapter(
                &book,
                frame,
                chapter,
                settings,
                settings.style.font_size,
                self.bottom_inset,
            )?
        };
        if self.bottom_inset != 0
            && let Some(card) = &self.card
        {
            super::load_marks(card.root, &mut next);
        }
        // Startup can skip empty items or use a fallback layout. Explicit
        // navigation must reach the requested byte with the current type.
        if next.settings() != settings
            || next.reader().chapter_index() != Some(chapter)
            || !next.restore(target)?
            || !next.reader().page_range().contains(&offset)
        {
            return Err("Cannot display exact position".into());
        }
        Ok(next)
    }
}
