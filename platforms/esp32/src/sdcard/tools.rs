//! The panel acknowledgement is the boundary for reading time and turns.
use super::{Result, Session};
use crate::{
    FONT,
    waveshare::{Button, render_screen},
};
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

    /// Call after presenting the initial page. Calibration frames do not count.
    pub fn presented(&mut self) {
        self.acknowledge(self.screen.anchor(), Effects::default());
        self.remember_book();
    }

    pub(super) fn acknowledge(&mut self, previous: ReadingPosition, effects: Effects) {
        let book = self.reader().book_id();
        // A host can also start directly with press(). Keep the pre-turn
        // anchor so the first acknowledged turn counts in that case.
        if self.displayed.is_none() {
            self.tools.event(book, previous, Cause::Open);
        }
        let anchor = self.screen.anchor();
        self.displayed = Some(anchor);
        for cause in effects.events.into_iter().flatten() {
            self.tools.event(book, anchor, cause);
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
        if let Some(anchor) = self.displayed {
            self.tools.event(self.reader().book_id(), anchor, cause);
        }
    }

    pub(super) fn close_book(&mut self) {
        self.displayed_event(Cause::Close);
        self.displayed = None;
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
            self.tools.open()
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
        let effects = self.policy.changed(change);
        if effects.refresh != Refresh::None {
            if !self.tools.draw(self.screen.reader(), frame, FONT)? {
                render_screen(&self.screen, frame)?;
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
