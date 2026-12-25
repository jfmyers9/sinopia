//! Apply a confirmed, exact sync mapping on the single-writer mounted card.
use super::{Result, Session, open_chapter, render_screen_with_footer};
use alloc::rc::Rc;
use sinopia_core::{
    Display, Frame, ProgressStore, Publication, ReadingPosition, controls::ReaderScreen,
};
use sinopia_reader::{Effects, Limits};
use sinopia_storage::ReadSeekReader;
use std::fs::File;

impl Session<'_> {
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
        if self.policy.accepts_input()
            || self.library_open()
            || self.tools.active()
            || self.screen.menu_open()
            || self.displayed != Some(previous)
            || self.screen.anchor() != previous
        {
            return Err("Sync requires the reviewed, suspended page".into());
        }

        let id = self.reader().book_id();
        let reading_footer = self.reading_footer;
        let battery = self.battery;
        let card = self.card.as_ref().ok_or("No mounted card")?;
        #[cfg(not(target_os = "espidf"))]
        super::check_state_paths(card.root)?;
        // A first page may have no save. A known failed turn may still have
        // the preceding save, and must remain retryable until sync commits.
        let saved = card.progress.load(id)?;
        if self.pending.position != Some(previous)
            && saved.is_some_and(|position| position != previous)
        {
            return Err("Saved position changed".into());
        }

        // Check the small record before opening a second EPUB, allocating a
        // decoder and replaying a possibly long chapter.
        let mut next = self.sync_target(frame, target)?;
        // Render into the existing frame. Keep the original reader intact so
        // rollback needs neither a second frame nor further EPUB reads.
        let mut presented = false;
        let result = (|| -> Result<()> {
            render_screen_with_footer(&mut next, frame, reading_footer, battery)?;
            if frame.pixels().iter().all(|&byte| byte == 255) {
                return Err("Empty sync page".into());
            }
            display.present(frame)?;
            presented = true;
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
            card.progress.save(id, target)?;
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
        self.pending.position = None;
        self.acknowledge(previous, Effects::default());
        self.resume_reading();
        Ok(())
    }

    fn sync_target(&self, frame: &Frame, target: ReadingPosition) -> Result<ReaderScreen<'static>> {
        let chapter = target.chapter.ok_or("Expected an EPUB position")? as usize;
        let offset = usize::try_from(target.byte_offset)?;
        let limits = Limits::embedded().epub;
        if chapter >= self.reader().chapter_count() || offset >= limits.chapter_bytes {
            return Err("Sync position out of bounds".into());
        }
        let path = self.path().ok_or("No mounted book")?;
        #[cfg(not(target_os = "espidf"))]
        if !path.symlink_metadata()?.is_file() {
            return Err("Book unavailable".into());
        }
        let book = Rc::new(Publication::with_limits(
            ReadSeekReader::new(File::open(path)?),
            limits,
        )?);
        if book.book_id() != self.reader().book_id() {
            return Err("Book changed".into());
        }
        let settings = self.screen.settings();
        let mut next = open_chapter(
            &book,
            frame,
            chapter,
            settings,
            settings.style.font_size,
            self.bottom_inset,
        )?;
        // Ordinary startup can skip an empty chapter or fall back to another
        // layout. Sync must reach the requested byte with the current type.
        if next.settings() != settings
            || next.reader().chapter_index() != Some(chapter)
            || !next.restore(target)?
            || !next.reader().page_range().contains(&offset)
        {
            return Err("Cannot display exact sync position".into());
        }
        Ok(next)
    }
}
