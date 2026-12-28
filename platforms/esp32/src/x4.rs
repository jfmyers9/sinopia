//! X4 Pro reading loop shared by mounted readers, the simulator and the S3 diagnostic.
//! Hosts supply mounted storage, input and a synchronous display. Sleep here
//! retains RAM. A cold boot instead reopens the last acknowledged card save.
pub mod connect;
pub mod daily;
pub mod input;
pub mod light;
pub mod menu;
mod profile;
#[cfg(feature = "catalog")]
pub mod time_log;

/// Share the bundled reader font with device overlays.
pub const UI_FONT: &[u8] = crate::FONT;

use crate::{
    sdcard::{Session, ShelfLabels},
    waveshare::Button,
};
use alloc::boxed::Box;
use sinopia_core::{Display, Frame, PixelFormat, controls::TypeLabels, touch::Gesture};
use std::{io, path::Path};

type Result<T> = core::result::Result<T, Box<dyn core::error::Error>>;

/// Fixed names for small FAT preferences, including both rotation siblings.
pub(crate) fn preference_path(
    root: &Path,
    filename: &str,
    writing: bool,
) -> io::Result<std::path::PathBuf> {
    let dir = root.join("Sinopia");
    if !profile::inspect(&dir, true, writing)? && writing {
        std::fs::create_dir(&dir)?;
    }
    let path = dir.join(filename);
    // Host cards may contain links or special files that FAT cannot represent.
    #[cfg(not(target_os = "espidf"))]
    {
        profile::inspect(&path, false, writing)?;
        profile::inspect(&path.with_extension("bak"), false, writing)?;
        if writing {
            profile::inspect(&path.with_extension("new"), false, true)?;
        }
    }
    Ok(path)
}

/// Labels for the X4 Pro shelf.
pub const SHELF_LABELS: ShelfLabels = ShelfLabels {
    daily: false,
    browse: "",
    actions: "",
    empty: "Add EPUBs to Books",
    scan_error: "Cannot read this page. Check the card.",
    open_error: "Cannot open this book.",
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Button(Button),
    Touch(Gesture),
    /// Both portrait points from a released selection handle.
    Drag((u16, u16), (u16, u16)),
    /// Dedicated Home pad held and released. Only the daily reader handles it.
    HoldHome,
    Sleep,
    Wake,
    /// Advance at most one pending collection or dictionary batch.
    Poll,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    ColdReader,
    ColdShelf,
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
    fn validate(frame: &Frame) -> Result<()> {
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err(
                io::Error::new(io::ErrorKind::InvalidInput, "Expected X4 Pro frame").into(),
            );
        }
        Ok(())
    }

    /// Start with a host-selected reader (simulator or diagnostic).
    pub fn new(session: Session<'a>, frame: Frame) -> Result<Self> {
        Self::validate(&frame)?;
        Ok(Self {
            session,
            frame,
            state: State::ColdReader,
        })
    }

    /// Prepare a mounted card. Call start to present the remembered passage
    /// or the root shelf, then step with SHELF_LABELS for native input.
    pub fn open(root: &'a Path, frame: Frame) -> Result<Self> {
        Self::validate(&frame)?;
        Self::mounted(root, frame, || TypeLabels {
            smaller: "−",
            larger: "+",
            apply: "Apply",
            cancel: "Cancel",
        })
    }

    fn mounted(root: &'a Path, frame: Frame, labels: fn() -> TypeLabels<'static>) -> Result<Self> {
        let session = Session::mounted(root, &frame, labels)?;
        Self::from_session(session, frame)
    }

    fn mounted_daily(
        root: &'a Path,
        frame: Frame,
        bottom_inset: u16,
        battery: Option<(u8, bool)>,
        labels: fn() -> TypeLabels<'static>,
    ) -> Result<Self> {
        let session = Session::mounted_with_footer(root, &frame, bottom_inset, battery, labels)?;
        Self::from_session(session, frame)
    }

    fn from_session(session: Session<'a>, frame: Frame) -> Result<Self> {
        let state = if session.path().is_some() {
            State::ColdReader
        } else {
            State::ColdShelf
        };
        Ok(Self {
            session,
            frame,
            state,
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
        self.start_with_labels(display, &SHELF_LABELS)
    }

    fn start_with_labels<D: Display>(&mut self, display: &mut D, labels: &ShelfLabels) -> Result<()>
    where
        D::Error: core::error::Error + 'static,
    {
        match self.state {
            State::ColdShelf => {
                self.state = State::Failed;
                self.session
                    .present_library(&mut self.frame, display, labels)?;
            }
            State::ColdReader => {
                self.state = State::Failed;
                self.session.render_page(&mut self.frame)?;
                display.present(&self.frame)?;
                self.session.presented();
            }
            _ => return Err(io::Error::other("X4 Pro session already started").into()),
        }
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
            State::ColdReader | State::ColdShelf | State::Failed => {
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
            Event::Poll if self.session.collection_loading() => {
                self.session
                    .poll_collection(&mut self.frame, display, labels)?;
            }
            Event::Poll if self.session.tools().loading() => {
                self.session.poll_tools(&mut self.frame, display)?;
            }
            Event::Poll | Event::HoldHome | Event::Drag(..) => {}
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
