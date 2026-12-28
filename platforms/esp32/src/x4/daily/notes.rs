//! A note is transient. Keep the last acknowledged book frame intact under
//! the sheet, including the footer, so closing cannot move the passage.
use super::{App, Display, Event, Frame, Host, Input, Reader, Result, State, View, io, menu};
use alloc::boxed::Box;
use core::cell::Cell;
use sinopia_core::{ReadingPosition, touch::Gesture};
use sinopia_reader::notes::{Action, Panel};

/// One preflight result, consumed or discarded on the next input. The board
/// needs to choose the display waveform before dispatching the gesture.
pub(super) type Hit = Cell<Option<(Input, Option<Box<Panel>>)>>;

pub(super) fn draw(note: &mut Panel, frame: &mut Frame, app: &App<'_>) {
    super::copy_page(frame, app);
    let reader = app.session().reader();
    note.draw(frame, reader);
}

impl Reader<'_> {
    pub(super) fn link_at(&self, input: Input) -> Option<Box<Panel>> {
        let Input::Reader(Event::Touch(Gesture::Tap(x, y))) = input else {
            return None;
        };
        let session = self.app.session();
        if !self.reading() || (session.shows_footer() && y >= 752) {
            return None;
        }
        Panel::at(session.reader(), x, y).map(Box::new)
    }

    pub(super) fn reading_menu(&self, host: &mut impl Host) -> menu::Menu {
        let session = self.app.session();
        let worker = host.reviewer();
        let mut menu = menu::Menu::new(worker.is_some())
            .links(session.reader().page_may_have_links(), session.can_return());
        menu.reading_time = worker.is_some_and(|w| w.supports_reading_time());
        menu
    }

    pub(super) fn open_note(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        mut note: Box<Panel>,
    ) -> Result<bool> {
        self.show_on_page(panel, host, |frame, app| {
            draw(&mut note, frame, app);
            Ok(View::Note(note))
        })
    }

    pub(super) fn note_input(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        event: Event,
    ) -> Result<bool> {
        let Some(overlay) = &mut self.overlay else {
            return Ok(false);
        };
        let View::Note(note) = &mut overlay.view else {
            return Ok(false);
        };
        let reader = self.app.session().reader();
        let outcome = match event {
            Event::Touch(Gesture::Tap(x, y)) => note.tap(reader, x, y),
            Event::Button(button) => note.command(reader, button.menu_command()),
            _ => return Ok(false),
        };
        match outcome {
            Action::Close => self.close(panel, host),
            Action::Jump(target) => self.jump_link(panel, host, Some(target)),
            Action::Stay => {
                draw(note, &mut overlay.frame, &self.app);
                if let Err(error) = panel.present(&overlay.frame) {
                    // The selected item may have changed. Never leave a
                    // target armed if its preview was not acknowledged.
                    overlay.view = View::ChapterUnavailable;
                    return Err(error.into());
                }
                Ok(false)
            }
        }
    }

    pub(super) fn jump_link(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        target: Option<ReadingPosition>,
    ) -> Result<bool> {
        if self
            .app
            .session
            .visit_link(&mut self.app.frame, panel, target)
            .is_err()
        {
            return self.show(panel, host, View::ChapterUnavailable);
        }
        self.app.state = State::Awake;
        self.overlay = None;
        Ok(false)
    }
}
