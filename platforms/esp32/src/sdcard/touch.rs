//! Both firmware and the simulator receive classified framebuffer gestures.
use super::{Result, Session, ShelfLabels};
use crate::{
    FONT,
    waveshare::{Button, dispatch},
};
use sinopia_core::{
    Display, Frame,
    controls::{Change, Command, TypeLabels},
    touch::{Gesture, PageAction, page},
};
use sinopia_reader::app::Intent;

impl Session<'_> {
    /// Only the frontmost surface handles a contact, including a miss.
    pub fn touch<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        gesture: Gesture,
        labels: &ShelfLabels,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        if !self.policy.accepts_input() {
            return Ok(Change::None);
        }
        if self.library_open() {
            return self.touch_shelf(frame, display, gesture, labels);
        }
        if self.tools.active() {
            return self.touch_tools(frame, display, gesture);
        }

        if self.note.is_some() {
            return self.note_touch(frame, display, gesture);
        }
        if self.bottom_inset == 0
            && self.path.is_some()
            && !self.screen.menu_open()
            && let Gesture::Tap(x, y) = gesture
            && let Some(note) = sinopia_reader::notes::Panel::at(self.reader(), x, y)
        {
            return self.present_note(frame, display, alloc::boxed::Box::new(note), Change::Opened);
        }
        let previous = self.screen.anchor();
        let focus = self.screen.menu_draft().map(|(_, row)| row);
        let command = if focus.is_some() {
            let Some(command) = self.screen.type_touch(frame, gesture) else {
                return Ok(Change::None);
            };
            command
        } else {
            match page(frame, gesture) {
                Some(PageAction::Turn(input)) => Command::Turn(input),
                Some(PageAction::Typography) => Command::Menu,
                Some(PageAction::Library) => {
                    return self.show_library(frame, display, Intent::Library, labels);
                }
                Some(PageAction::Tools) => return self.press_tools(frame, display, Button::Tools),
                Some(PageAction::Lookup(..)) => return self.touch_tools(frame, display, gesture),
                None => return Ok(Change::None),
            }
        };
        let (mut change, mut effects) =
            dispatch(&mut self.policy, &mut self.screen, frame, command)?;
        // Hitting an adjustment limit can still focus a different row.
        if change == Change::None && self.screen.menu_draft().map(|(_, row)| row) != focus {
            change = Change::Redraw;
            effects = self.policy.changed(change);
        }
        let labels = TypeLabels {
            smaller: "−",
            larger: "+",
            apply: "Apply",
            cancel: "Cancel",
        };
        self.show_reader(frame, display, previous, change, effects, labels)
    }

    fn touch_tools<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        gesture: Gesture,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        let change = self.tools.touch(gesture, self.screen.reader(), frame, FONT);
        self.show_tools(frame, display, change)
    }
}
