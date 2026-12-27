//! Per-book internal jumps. Previews have no position of their own. Only
//! explicit Go to or Jump back may change the acknowledged passage.
use super::{Result, Session};
use crate::waveshare::Button;
use alloc::boxed::Box;
use sinopia_core::{Display, Frame, Input, ReadingPosition};
use sinopia_core::{controls::Change, touch::Gesture};
use sinopia_reader::notes::{Action, Panel};

impl Session<'_> {
    pub(crate) fn can_return(&self) -> bool {
        self.history
            .as_ref()
            .is_some_and(|trail| trail.target(Input::Previous).is_some())
    }

    /// Keep the short trail on the heap, allocated only for readers who jump.
    /// The existing exact-restore transaction checks the edition and the save,
    /// presents the new frame and only then commits it. A rejected refresh or
    /// failed card write leaves the trail untouched and the reader suspended.
    pub(crate) fn visit_link<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        target: Option<ReadingPosition>,
    ) -> Result<()>
    where
        D::Error: core::error::Error + 'static,
    {
        let previous = self.displayed.ok_or("No displayed passage")?;
        if let Some(target) = target {
            self.restore_sync(frame, display, previous, target)?;
            self.history
                .get_or_insert_with(Default::default)
                .record(previous, target);
        } else {
            let mut trail = self.history.take().ok_or("No previous passage")?;
            let moved = trail.navigate(Input::Previous, previous, |position| {
                self.restore_sync(frame, display, previous, position)
                    .map(|()| true)
            });
            self.history = Some(trail);
            if !moved? {
                return Err("No previous passage".into());
            }
        }
        if self.displayed != Some(previous) {
            self.acknowledge(previous, self.policy.jumped());
        }
        Ok(())
    }
}

// The three-button host has no separate overlay buffer. Recreate the
// underlying page in its sole frame before each paint. Long notes use the
// shared reader's own page cursor and never press the book's page keys.
impl Session<'_> {
    pub(super) fn present_note<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        mut note: Box<Panel>,
        change: Change,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        self.render_page(frame)?;
        let reader = self.reader();
        note.draw(frame, reader.body_font(), reader.font_size());
        display.present(frame)?;
        self.note = Some(note);
        let effects = self.policy.changed(change);
        self.acknowledge(self.screen.anchor(), effects);
        Ok(change)
    }

    pub(super) fn note_key<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        button: Button,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        let mut note = self.note.take().ok_or("No note open")?;
        let action = note.command(self.reader(), button.menu_command());
        self.note_action(frame, display, note, action)
    }

    pub(super) fn note_touch<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        gesture: Gesture,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        let Gesture::Tap(x, y) = gesture else {
            return Ok(Change::None);
        };
        let mut note = self.note.take().ok_or("No note open")?;
        let action = note.tap(self.reader(), x, y);
        self.note_action(frame, display, note, action)
    }

    fn note_action<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        note: Box<Panel>,
        action: Action,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        match action {
            Action::Stay => self.present_note(frame, display, note, Change::Redraw),
            Action::Jump(target) => {
                drop(note);
                self.follow_note(frame, display, Some(target))
            }
            Action::Close => {
                self.render_page(frame)?;
                display.present(frame)?;
                let effects = self.policy.changed(Change::Closed);
                self.acknowledge(self.screen.anchor(), effects);
                Ok(Change::Closed)
            }
        }
    }

    pub(super) fn follow_note<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        target: Option<ReadingPosition>,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        self.suspend_reading();
        if self.visit_link(frame, display, target).is_err() {
            // A stale card or a rejected jump cannot leave a stale action
            // active. Re-present the original passage before making it visible.
            self.render_page(frame)?;
            display.present(frame)?;
            self.resume_reading();
        }
        let effects = self.policy.changed(Change::Closed);
        self.acknowledge(self.screen.anchor(), effects);
        Ok(Change::Closed)
    }
}
