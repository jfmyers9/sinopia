//! X4 Pro reading loop shared by the simulator and the pin-free S3 diagnostic.
//! Hosts supply mounted storage, input and a synchronous display. Sleep here
//! retains RAM. A cold boot instead reopens the last acknowledged card save.
pub mod input;

use crate::{
    sdcard::{Session, ShelfLabels},
    waveshare::{Button, render_screen},
};
use alloc::boxed::Box;
use sinopia_core::{Display, Frame, PixelFormat, touch::Gesture};
use std::io;

type Result<T> = core::result::Result<T, Box<dyn core::error::Error>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Button(Button),
    Touch(Gesture),
    Sleep,
    Wake,
    /// Advance at most one pending dictionary batch.
    Poll,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Cold,
    Awake,
    Sleeping,
    Failed,
}

pub struct App<'a> {
    session: Session<'a>,
    frame: Frame,
    state: State,
}

impl<'a> App<'a> {
    pub fn new(session: Session<'a>, frame: Frame) -> Result<Self> {
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err(
                io::Error::new(io::ErrorKind::InvalidInput, "Expected X4 Pro frame").into(),
            );
        }
        Ok(Self {
            session,
            frame,
            state: State::Cold,
        })
    }

    pub fn session(&self) -> &Session<'a> {
        &self.session
    }

    /// May contain an unacknowledged draw after an error. Consult displayed()
    /// for the anchor that actually reached the panel.
    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    pub fn sleeping(&self) -> bool {
        self.state == State::Sleeping
    }

    pub fn start<D: Display>(&mut self, display: &mut D) -> Result<()>
    where
        D::Error: core::error::Error + 'static,
    {
        if self.state != State::Cold {
            return Err(io::Error::other("X4 Pro session already started").into());
        }
        self.state = State::Failed;
        render_screen(self.session.screen(), &mut self.frame)?;
        display.present(&self.frame)?;
        self.session.presented();
        self.state = State::Awake;
        Ok(())
    }

    /// After a rejected navigation, a reader may already have advanced in
    /// memory. Require a new session before accepting further input. A wake
    /// can be retried since it only re-presents the retained frame.
    pub fn step<D: Display>(
        &mut self,
        display: &mut D,
        event: Event,
        labels: &ShelfLabels,
    ) -> Result<()>
    where
        D::Error: core::error::Error + 'static,
    {
        match self.state {
            State::Cold | State::Failed => {
                return Err(io::Error::other("X4 Pro session unavailable").into());
            }
            State::Sleeping => {
                if event == Event::Wake {
                    display.present(&self.frame)?;
                    self.session.resume_reading();
                    self.state = State::Awake;
                }
                return Ok(());
            }
            State::Awake => {}
        }
        self.state = State::Failed;
        match event {
            Event::Sleep => {
                self.session.suspend_reading();
                self.state = State::Sleeping;
                return Ok(());
            }
            Event::Wake => {}
            Event::Button(key) => {
                self.session
                    .press_with_shelf_labels(&mut self.frame, display, key, labels)?;
            }
            Event::Touch(gesture) => {
                self.session
                    .touch(&mut self.frame, display, gesture, labels)?;
            }
            Event::Poll if self.session.tools().loading() => {
                self.session.poll_tools(&mut self.frame, display)?;
            }
            Event::Poll => {}
        }
        self.state = State::Awake;
        Ok(())
    }
}

pub mod panel;

/// CRC of the bytes on the simulated panel bus for an App frame.
pub fn panel_crc(frame: &Frame) -> u32 {
    let mut hash = crc32fast::Hasher::new();
    let Ok(()) = panel::scan::<core::convert::Infallible>(frame, |_, bytes| {
        hash.update(bytes);
        Ok(())
    });
    hash.finalize()
}
