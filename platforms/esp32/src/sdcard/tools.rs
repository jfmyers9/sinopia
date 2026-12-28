//! The panel acknowledgement is the boundary for reading time and turns.
use super::{Result, Session};
use crate::{FONT, waveshare::Button};
use sinopia_core::{
    Display, Frame, ReadingPosition,
    controls::{Cause, Change},
};
use sinopia_device::Tools;
use sinopia_reader::{Effects, Refresh};

impl Session<'_> {
    pub fn tools(&self) -> &Tools {
        &self.tools
    }

    /// Replace a suspended selection with dictionary tools in one presentation.
    pub(crate) fn define_selection(
        &mut self,
        frame: &mut Frame,
        display: &mut impl Display<Error = std::io::Error>,
        selection: &sinopia_core::selection::Selection,
    ) -> Result<()> {
        let change = self.tools.define_selection(self.screen.reader(), selection);
        if change != Change::Opened {
            return Err("Invalid dictionary selection".into());
        }
        self.resume_reading();
        self.show_tools(frame, display, change)?;
        Ok(())
    }

    /// Transfer a held word to the X4 marks editor. Restore the backing
    /// page in memory so cancelling the editor returns to the clean book.
    /// The caller immediately presents the new overlay, never the backing
    /// page. Keep the reading clock paused throughout the transition.
    pub(crate) fn begin_dictionary_highlight(
        &mut self,
        frame: &mut Frame,
        gesture: sinopia_core::touch::Gesture,
    ) -> Result<Option<sinopia_core::selection::Selection>> {
        if !self.policy.accepts_input()
            || self.bottom_inset == 0
            || self.displayed != Some(self.screen.anchor())
        {
            return Ok(None);
        }
        let Some(selection) = self
            .tools
            .dictionary_highlight(self.screen.reader(), frame, gesture)
        else {
            return Ok(None);
        };
        self.render_page(frame)?;
        let change = self.tools.command(
            sinopia_core::controls::Command::Back,
            self.screen.reader(),
            frame,
            FONT,
        );
        let effects = self.policy.changed(change);
        self.suspend_reading();
        self.acknowledge(self.screen.anchor(), effects);
        Ok(Some(selection))
    }
    fn reading_event(
        &mut self,
        book: sinopia_core::BookId,
        position: ReadingPosition,
        cause: Cause,
    ) {
        #[cfg(feature = "catalog")]
        let before = self.tools.totals().active_ms;
        self.tools.event(book, position, cause);
        #[cfg(feature = "catalog")]
        if let Some(card) = self.card.as_ref().filter(|c| c.mounted_shelf) {
            use crate::x4::time_log;
            if cause == Cause::Open {
                self.time_log = Default::default();
                match time_log::preference(card.root, book) {
                    Ok(pref) => self.time_log.on = pref.on,
                    Err(_) => self.time_log.failed = true,
                }
            }
            if self.time_log.on {
                let ms = if cause == Cause::Open {
                    0
                } else {
                    self.tools.totals().active_ms.saturating_sub(before)
                };
                let page = self.reader().progress().book_permille;
                self.time_log
                    .record(card.root, book, time_log::utc(), page, ms);
            }
        }
    }

    /// Call after presenting the initial page. Calibration frames do not count.
    pub fn presented(&mut self) {
        self.acknowledge(self.screen.anchor(), Effects::default());
        self.remember_book();
    }

    pub(super) fn acknowledge(&mut self, previous: ReadingPosition, effects: Effects) {
        let book = self.reader().book_id();
        // A host can also start directly with press(). Keep the pre-turn
        // anchor so the first acknowledged turn counts in that case.
        if let Some(open) = self.policy.lifecycle(Cause::Open) {
            if self.card.as_ref().is_some_and(|c| c.mounted_shelf) {
                self.tools.enable_calendar();
            }
            self.reading_event(book, previous, open);
        }
        let anchor = self.screen.anchor();
        self.displayed = Some(anchor);
        for cause in effects.events.into_iter().flatten() {
            self.reading_event(book, anchor, cause);
        }
    }

    /// Settle the visible interval when the host enters sleep. Suspension
    /// is independent of whether a shelf, tools panel or Aa hides the page.
    pub fn suspend_reading(&mut self) {
        self.displayed_event(Cause::Suspend);
    }

    /// Call only after the wake repaint succeeds. The same book and any
    /// open overlay remain active. A failed wake must leave time paused.
    pub fn resume_reading(&mut self) {
        self.displayed_event(Cause::Resume);
    }

    fn displayed_event(&mut self, cause: Cause) {
        // A failed display may have advanced the in-memory reader.
        if let Some(anchor) = self.displayed
            && let Some(cause) = self.policy.lifecycle(cause)
        {
            self.reading_event(self.reader().book_id(), anchor, cause);
        }
    }

    pub(super) fn close_book(&mut self) {
        self.displayed_event(Cause::Close);
        self.displayed = None;
        self.history = None;
        self.note = None;
    }

    pub(super) fn press_tools<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        button: Button,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        let change = if button == Button::Tools {
            // The X4 daily reader has its own chapter panel and retained frame.
            if self.bottom_inset == 0
                && self.path.is_some()
                && (self.can_return() || self.reader().page_may_have_links())
            {
                self.tools.open_with_links(self.can_return())
            } else {
                self.tools.open()
            }
        } else {
            self.tools
                .command(button.menu_command(), self.screen.reader(), frame, FONT)
        };
        self.show_tools(frame, display, change)
    }

    /// Run at most one dictionary batch between input checks. Only the
    /// completion redraws. At rest the firmware blocks on the key channel.
    pub fn poll_tools<D: Display>(&mut self, frame: &mut Frame, display: &mut D) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        if !self.policy.accepts_input() {
            return Ok(Change::None);
        }
        let change = self.tools.advance(self.screen.reader());
        self.show_tools(frame, display, change)
    }

    pub(super) fn show_tools<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        change: Change,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        if self.tools.take_links_request() {
            let note = sinopia_reader::notes::Panel::list(self.reader());
            return self.present_note(frame, display, alloc::boxed::Box::new(note), Change::Redraw);
        }
        if self.tools.take_return_request() {
            return self.follow_note(frame, display, None);
        }
        let effects = self.policy.changed(change);
        if effects.refresh != Refresh::None {
            if self.bottom_inset != 0 {
                self.tools.enable_dictionary_highlights();
            }
            if !self.tools.draw(self.screen.reader(), frame, FONT)? {
                self.render_page(frame)?;
            }
            display.present(frame)?;
            self.acknowledge(self.screen.anchor(), effects);
        }
        Ok(change)
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        self.close_book();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BOOK, checksum, waveshare::render_screen};
    use sinopia_core::Input;
    use sinopia_reader::Limits;
    use std::{env, format, fs, io, path::PathBuf};

    struct Card(PathBuf);

    impl Drop for Card {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[derive(Default)]
    struct Panel {
        reject: bool,
        visible: u32,
    }

    impl Display for Panel {
        type Error = io::Error;

        fn present(&mut self, frame: &Frame) -> io::Result<()> {
            if self.reject {
                return Err(io::Error::other("repaint failed"));
            }
            self.visible = checksum(frame);
            Ok(())
        }
    }

    #[test]
    fn dictionary_handoff_keeps_the_passage_suspended_and_restores_the_clean_frame() {
        use sinopia_core::touch::Gesture::{Hold, Tap};
        let root = env::temp_dir().join(format!("sinopia-held-word-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let card = Card(root);
        let state = card.0.join("Sinopia");
        fs::create_dir(&state).unwrap();
        fs::write(card.0.join("clock.epub"), BOOK).unwrap();
        fs::write(state.join("last.txt"), "clock.epub").unwrap();
        fs::write(state.join("dictionary.ifo"),b"StarDict's dict ifo file\nversion=2.4.2\nwordcount=1\nidxfilesize=16\nbookname=Test\nsametypesequence=m\n").unwrap();
        fs::write(state.join("dictionary.idx"), b"harbour\0\0\0\0\0\0\0\0\x03").unwrap();
        fs::write(state.join("dictionary.dict"), b"Bay").unwrap();
        let mut frame = Limits::embedded().frame(480, 800).unwrap();
        let mut panel = Panel::default();
        let mut session = Session::mounted_with_footer(
            &card.0,
            &frame,
            48,
            None,
            crate::sdcard::three_button_labels,
        )
        .unwrap();
        session.render_page(&mut frame).unwrap();
        panel.present(&frame).unwrap();
        session.presented();
        let page = panel.visible;
        let anchor = session.displayed();
        for expanded in [false, true] {
            assert_eq!(
                session
                    .touch(
                        &mut frame,
                        &mut panel,
                        Hold(135, 50),
                        &crate::sdcard::ShelfLabels::BUTTONS
                    )
                    .unwrap(),
                Change::Opened
            );
            if expanded {
                assert_eq!(
                    session
                        .touch(
                            &mut frame,
                            &mut panel,
                            Tap(350, 750),
                            &crate::sdcard::ShelfLabels::BUTTONS
                        )
                        .unwrap(),
                    Change::Redraw
                );
            }
            let result = panel.visible;
            assert_ne!(page, result);
            assert!(
                session
                    .begin_dictionary_highlight(&mut frame, Tap(100, 750))
                    .unwrap()
                    .is_none()
            );
            let selection = session
                .begin_dictionary_highlight(&mut frame, Tap(240, 750))
                .unwrap()
                .unwrap();
            assert!(selection.anchored());
            assert_eq!(&session.reader().page_text()[selection.range()], "Harbour");
            assert!(!session.tools().active());
            assert!(!session.policy.accepts_input());
            assert_eq!(session.displayed(), anchor);
            assert_eq!(panel.visible, result);
            assert_eq!(checksum(&frame), page);
            panel.present(&frame).unwrap();
            session.resume_reading();
            assert!(session.policy.visible());
            assert_eq!(session.tools().totals().turns, 0);
        }
    }

    #[test]
    fn sleep_preserves_the_displayed_book_and_each_hidden_surface() {
        use Button::{HoldMiddle, Middle, Page, Tools};
        let root = env::temp_dir().join(format!("sinopia-sleep-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let card = Card(root);
        fs::write(card.0.join("clock.epub"), BOOK).unwrap();
        let mut frame = Limits::embedded().frame(480, 800).unwrap();
        let mut panel = Panel::default();
        let mut session = Session::open(Some(&card.0), &frame, |_| {}).unwrap();
        let id = session.reader().book_id();
        let progress = card.0.join(format!("Sinopia/{id}.position"));

        session.suspend_reading();
        session.resume_reading();
        assert!(session.displayed.is_none());
        assert_eq!(session.tools().totals().sessions, 0);
        render_screen(session.screen(), &mut frame).unwrap();
        panel.present(&frame).unwrap();
        session.presented();
        let start = session.screen().anchor();
        let turn = Page(Input::Next);
        session.suspend_reading();
        session.suspend_reading();
        panel.reject = true;
        assert!(panel.present(&frame).is_err());
        assert!(!session.policy.accepts_input());
        assert_eq!(
            session.press(&mut frame, &mut panel, turn).unwrap(),
            Change::None
        );
        assert_eq!(session.screen().anchor(), start);
        assert_eq!(session.tools().totals().turns, 0);
        panel.reject = false;
        panel.present(&frame).unwrap();
        session.resume_reading();
        session.resume_reading();
        assert!(session.policy.visible());
        assert!(!progress.exists());

        assert_eq!(
            session.press(&mut frame, &mut panel, turn).unwrap(),
            Change::Turned
        );
        let page = panel.visible;
        let anchor = session.screen().anchor();
        let save = fs::read(&progress).unwrap();
        for open in [HoldMiddle, Tools, Middle] {
            assert_eq!(
                session.press(&mut frame, &mut panel, open).unwrap(),
                Change::Opened
            );
            match open {
                HoldMiddle => assert!(session.shelf().is_some()),
                Tools => assert_eq!(
                    session.press(&mut frame, &mut panel, Middle).unwrap(),
                    Change::Redraw
                ),
                Middle => assert_eq!(
                    session.press(&mut frame, &mut panel, turn).unwrap(),
                    Change::Redraw
                ),
                Page(_) => unreachable!(),
            }
            let draft = session.screen().menu_draft();
            let hidden = session.tools().totals();
            let overlay = panel.visible;
            assert_ne!(overlay, page);
            assert_eq!((hidden.sessions, hidden.turns), (1, 1));
            session.suspend_reading();
            assert!(!session.policy.accepts_input());
            panel.present(&frame).unwrap();
            session.resume_reading();
            assert_eq!(panel.visible, overlay);
            assert!(session.policy.accepts_input());
            assert!(!session.policy.visible());
            assert_eq!(session.library_open(), open == HoldMiddle);
            assert_eq!(session.tools().active(), open == Tools);
            assert_eq!(session.screen().menu_draft(), draft);
            assert_eq!(session.displayed, Some(anchor));
            assert_eq!(
                session.press(&mut frame, &mut panel, HoldMiddle).unwrap(),
                Change::Closed
            );
            assert_eq!(session.tools().totals(), hidden);
            assert!(session.policy.visible());
            assert_eq!(panel.visible, page);
        }

        // A failed wake has no Resume. Shutdown uses the previous anchor
        // and leaves the checkpoint made on entry to sleep untouched.
        session.suspend_reading();
        let asleep = session.tools().totals();
        panel.reject = true;
        assert!(panel.present(&frame).is_err());
        session.close_book();
        session.resume_reading();
        assert!(!session.policy.accepts_input());
        assert_eq!(session.tools().totals(), asleep);
        drop(session);
        assert_eq!(fs::read(&progress).unwrap(), save);
        assert!(!progress.with_extension("bak").exists());
        let mut reopened = Session::open(Some(&card.0), &frame, |_| {}).unwrap();
        assert_eq!(reopened.screen().anchor(), anchor);
        panel.reject = false;
        render_screen(reopened.screen(), &mut frame).unwrap();
        panel.present(&frame).unwrap();
        reopened.presented();
        assert_eq!(panel.visible, page);
        assert_eq!(reopened.tools().totals(), asleep);
    }
}
