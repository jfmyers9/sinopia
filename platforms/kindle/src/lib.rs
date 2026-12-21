//! Synchronous Paperwhite simulator. The caller owns I/O and the input source.
#![no_std]

extern crate alloc;
#[cfg(feature = "filesystem")]
extern crate std;

#[cfg(feature = "filesystem")]
pub mod filesystem;

use alloc::rc::Rc;
use core::fmt;
use sinopia_core::{
    BookId, Display, EpubError, Frame, FrameError, ProgressStore, Publication, ReadAt,
    ReadingPosition, TextError, TextReader, TextStyle,
    controls::{Cause, Change, Command, ReaderScreen},
};
use sinopia_reader::{Limits, Refresh, Session};

/// Simulator defaults match the desktop profiles. A host can supply its own.
#[derive(Clone, Copy, Debug)]
pub struct Profile {
    pub width: u16,
    pub height: u16,
    pub font_size: u16,
}

pub const PW5: Profile = Profile {
    width: 1236,
    height: 1648,
    font_size: 42,
};
pub const PW6: Profile = Profile {
    width: 1264,
    height: 1680,
    font_size: 44,
};

/// Use the same publication key for the position and the size-only Aa menu.
pub trait Host: ProgressStore {
    fn load_size(&self, book: BookId) -> Result<Option<u16>, Self::Error>;
    fn save_size(&mut self, book: BookId, size: u16) -> Result<(), Self::Error>;

    /// The host can timestamp these notifications at the point of delivery.
    fn event(&mut self, _book: BookId, _anchor: ReadingPosition, _cause: Cause) {}
}

#[derive(Debug)]
pub enum Error<D, H> {
    Frame(FrameError),
    Book(EpubError),
    Display(D),
    Store(H),
}

enum End {
    Back,
    InputEnded,
}

impl Profile {
    /// Present the restored page, then pull one logical command at a time.
    /// Back outside Aa or end of input closes the session. Errors stop input
    /// immediately so no subsequent command acts on an unpresented layout.
    pub fn run<'a, D: Display, H: Host>(
        self,
        source: impl ReadAt<Error: fmt::Display> + 'a,
        font: &'a [u8],
        limits: &Limits,
        display: &mut D,
        host: &mut H,
        commands: impl IntoIterator<Item = Command>,
    ) -> Result<ReadingPosition, Error<D::Error, H::Error>> {
        let mut frame = limits
            .frame(self.width, self.height)
            .map_err(Error::Frame)?;
        let book = Publication::with_limits(source, limits.epub).map_err(Error::Book)?;
        self.read(book, font, &mut frame, display, host, commands)
            .map(|(anchor, _)| anchor)
    }

    // The filesystem shelf hands over its frame and the publication whose
    // identity it just checked. Leave subsequent commands for the shelf.
    fn read<'a, D: Display, H: Host>(
        self,
        book: Publication<'a>,
        font: &'a [u8],
        frame: &mut Frame,
        display: &mut D,
        host: &mut H,
        commands: impl IntoIterator<Item = Command>,
    ) -> Result<(ReadingPosition, End), Error<D::Error, H::Error>> {
        let id = book.book_id();
        let saved = host.load(id).map_err(Error::Store)?;
        let mut size = host
            .load_size(id)
            .map_err(Error::Store)?
            .unwrap_or(self.font_size);
        let book = Rc::new(book);
        let layout =
            |size| TextReader::from_publication(book.clone(), 0, font, frame, TextStyle::new(size));
        // A saved size from another panel may no longer fit.
        let reader = match layout(size) {
            Err(EpubError::Layout(TextError::InvalidSize | TextError::PageTooSmall))
                if size != self.font_size =>
            {
                size = self.font_size;
                layout(size)
            }
            result => result,
        }
        .map_err(Error::Book)?;
        let mut screen = ReaderScreen::new(reader, font, size);
        if let Some(position) = saved {
            // A stale position leaves the first readable page in place.
            screen.restore(position).map_err(Error::Book)?;
        }

        let mut present = |screen: &ReaderScreen<'_>, frame: &mut Frame| {
            screen
                .render(frame, font)
                .map_err(|e| Error::Book(EpubError::Layout(e)))?;
            display.present(frame).map_err(Error::Display)
        };
        present(&screen, frame)?;
        let mut shown = screen.anchor();
        host.event(id, shown, Cause::Open);
        let mut session = Session::default();
        let result = (|| {
            for command in commands {
                let (change, effects) = session
                    .dispatch(&mut screen, command, frame)
                    .map_err(Error::Book)?;
                if change == Change::Exit {
                    return Ok((shown, End::Back));
                }
                if effects.refresh != Refresh::None {
                    present(&screen, frame)?;
                    shown = screen.anchor();
                }
                for cause in effects.events.into_iter().flatten() {
                    host.event(id, shown, cause);
                }
                if effects.save_position {
                    host.save(id, shown).map_err(Error::Store)?;
                }
                if effects.save_settings {
                    host.save_size(id, screen.size()).map_err(Error::Store)?;
                }
            }
            Ok((shown, End::InputEnded))
        })();
        host.event(id, shown, Cause::Close);
        result
    }
}
