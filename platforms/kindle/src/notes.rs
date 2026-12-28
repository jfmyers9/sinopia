//! Navigation belongs to a single open book. The notes panel uses the
//! current reading surface and never takes a copy of the page or its save.
use crate::Event;
use sinopia_core::{
    Frame, Input, TextError,
    controls::{Change, Command, ReaderScreen},
    touch::{Direction, Gesture},
};
use sinopia_reader::{
    history::History,
    notes::{Action, Panel},
};

#[derive(Default)]
pub(crate) struct Navigation {
    panel: Option<Panel>,
    trail: History,
    pub toc: sinopia_core::toc::TocOverlay,
}

impl Navigation {
    pub fn draw(
        &mut self,
        screen: &ReaderScreen<'_>,
        frame: &mut Frame,
        font: &[u8],
    ) -> Result<bool, TextError> {
        if self.toc.draw(screen.reader(), frame, font)? {
            return Ok(true);
        }
        let Some(panel) = &mut self.panel else {
            return Ok(false);
        };
        screen.render(frame, font)?;
        screen.reader().underline_links(frame);
        panel.draw(frame, screen.reader());
        Ok(true)
    }

    #[cfg(feature = "bookorbit")]
    pub fn restore(
        &mut self,
        screen: &mut ReaderScreen<'_>,
        target: sinopia_core::ReadingPosition,
    ) -> bool {
        let from = screen.anchor();
        if screen.restore(target).unwrap_or(false) {
            self.trail.record(from, screen.anchor());
            true
        } else {
            false
        }
    }

    pub fn can_return(&self) -> bool {
        self.trail.target(Input::Previous).is_some()
    }

    pub fn go_back(&mut self, screen: &mut ReaderScreen<'_>) -> bool {
        self.trail
            .navigate(Input::Previous, screen.anchor(), |target| {
                screen.restore(target)
            })
            .unwrap_or(false)
    }

    /// Replace the tools menu, keeping the reading clock paused.
    pub fn list(&mut self, screen: &ReaderScreen<'_>) -> Change {
        self.panel = Some(Panel::list(screen.reader()));
        Change::Redraw
    }

    /// Only resolve a new tap after other modals declined it. The caller
    /// still routes a miss through the original tap zones.
    pub fn page(&mut self, event: Event, screen: &mut ReaderScreen<'_>) -> Option<Change> {
        match event {
            Event::Touch(Gesture::Tap(x, y)) => {
                self.panel = Some(Panel::at(screen.reader(), x, y)?);
                Some(Change::Opened)
            }
            Event::Command(Command::Back) if self.go_back(screen) => Some(Change::Redraw),
            _ => None,
        }
    }

    pub fn input(
        &mut self,
        event: Event,
        screen: &mut ReaderScreen<'_>,
        frame: &Frame,
    ) -> Option<Change> {
        if self.toc.is_open() {
            use sinopia_core::toc::TocAction;
            let cmd = match event {
                Event::Command(key) => Some(key),
                Event::Touch(g) => self.toc.touch_command(frame, g),
                _ => None,
            };
            return Some(match cmd.and_then(|key| self.toc.command(key, frame)) {
                Some(TocAction::Jump(index)) => {
                    let from = screen.anchor();
                    if screen.jump_to_chapter(index).unwrap_or(false) {
                        self.trail.record(from, screen.anchor());
                    }
                    Change::Closed
                }
                Some(TocAction::Closed) => Change::Closed,
                Some(TocAction::Redraw) => Change::Redraw,
                _ => Change::None,
            });
        }
        let panel = self.panel.as_mut()?;
        let reader = screen.reader();
        let action = match event {
            Event::Command(key) => panel.command(reader, key),
            Event::Touch(Gesture::Tap(x, y)) => panel.tap(reader, x, y),
            Event::Touch(Gesture::Swipe(Direction::Left | Direction::Up)) => {
                panel.command(reader, Command::Down)
            }
            Event::Touch(Gesture::Swipe(Direction::Right | Direction::Down)) => {
                panel.command(reader, Command::Up)
            }
            _ => return Some(Change::None),
        };
        match action {
            Action::Stay => return Some(Change::Redraw),
            Action::Close => (),
            Action::Jump(to) => {
                let from = screen.anchor();
                if to != from {
                    if !screen.restore(to).unwrap_or(false) {
                        return Some(Change::None);
                    }
                    self.trail.record(from, to);
                }
            }
        }
        self.panel = None;
        Some(Change::Closed)
    }
}
