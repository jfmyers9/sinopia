//! The panel acknowledgement is the boundary for reading time and turns.
use super::{Result, Session};
use crate::{
    FONT,
    waveshare::{Button, render_screen},
};
use sinopia_core::{
    Display, Frame, Input, ReadingPosition,
    controls::{Cause, Change, Command},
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

    pub(super) fn close_book(&mut self) {
        // A failed display may have advanced the in-memory reader.
        if let Some(anchor) = self.displayed.take() {
            self.tools
                .event(self.reader().book_id(), anchor, Cause::Close);
        }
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
        if self.screen.menu_open() {
            return Ok(Change::None);
        }
        let command = match button {
            Button::Page(Input::Previous) => Command::Up,
            Button::Page(Input::Next) => Command::Down,
            Button::Middle => Command::Select,
            Button::HoldMiddle => Command::Back,
            Button::Tools => {
                let change = self.tools.open();
                return self.show_tools(frame, display, change);
            }
        };
        let change = self
            .tools
            .command(command, self.screen.reader(), frame, FONT);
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

    fn show_tools<D: Display>(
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
