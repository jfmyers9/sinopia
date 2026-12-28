//! Synchronous Paperwhite simulator. The caller owns I/O and the input source.
#![no_std]

extern crate alloc;
#[cfg(feature = "filesystem")]
extern crate std;

#[cfg(feature = "bookorbit")]
mod bookorbit;
#[cfg(feature = "filesystem")]
mod dictionary;
#[cfg(feature = "filesystem")]
pub mod filesystem;
#[cfg(feature = "filesystem")]
mod notes;
#[cfg(feature = "filesystem")]
mod passages;
#[cfg(feature = "filesystem")]
mod tools;
#[cfg(feature = "filesystem")]
mod typography;

use alloc::rc::Rc;
use core::fmt;
use sinopia_core::{
    BookId, Display, EpubError, Frame, FrameError, ProgressStore, Publication, ReadAt,
    ReadingPosition, TextError, TextReader, TextStyle,
    controls::{Cause, Change, Command, ReaderScreen},
};
use sinopia_reader::{Effects, Limits, Refresh, Session};

/// One logical input. Hosts classify contacts in framebuffer coordinates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Command(Command),
    #[cfg(feature = "filesystem")]
    Touch(sinopia_core::touch::Gesture),
    /// Checkpoint reading time and ignore input until Wake or EOF.
    #[cfg(feature = "filesystem")]
    Sleep,
    /// Present the retained frame before resuming the reading clock.
    #[cfg(feature = "filesystem")]
    Wake,
    #[cfg(feature = "bookorbit")]
    Network,
}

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

struct Context<'a, H: Host> {
    host: &'a mut H,
    #[cfg(feature = "filesystem")]
    library: Option<filesystem::LibraryContext<'a, H::Error>>,
}

type Transition = (Change, Effects);

impl<H: Host> Context<'_, H> {
    fn event(&mut self, id: BookId, anchor: ReadingPosition, cause: Cause) {
        self.host.event(id, anchor, cause);
        #[cfg(feature = "filesystem")]
        if let Some(library) = &mut self.library {
            if cause == Cause::Open {
                // Only a presented book should move to the front on restart.
                // Reading remains available if this optional record fails.
                let _ = library.shelf.remember(id);
            }
            library.tools.event(id, anchor, cause);
        }
    }

    fn next<D: Display>(
        &mut self,
        inputs: &mut impl Iterator<Item = Event>,
        policy: &mut Session,
        screen: &mut ReaderScreen<'_>,
        frame: &Frame,
        _font: &[u8],
        _display: &mut D,
    ) -> Result<Option<Transition>, Error<D::Error, H::Error>> {
        #[cfg(feature = "filesystem")]
        if let Some(library) = &mut self.library {
            // Complete outstanding dictionary batches before blocking on input.
            if let Some(active) = &mut library.tools.active
                && active.tools.loading()
            {
                return Ok(Some(active.advance(screen)));
            }
            let input = library
                .tools
                .input(inputs, frame, _display)
                .map_err(Error::Display)?;
            return input
                .zip(library.tools.active.as_mut())
                .map(|(input, active)| {
                    active.dispatch(
                        input,
                        screen,
                        frame,
                        _font,
                        tools::Panels {
                            passages: &mut library.tools.passages,
                            prefs: library.tools.prefs,
                            #[cfg(feature = "bookorbit")]
                            orbit: library.tools.orbit.as_mut(),
                        },
                    )
                })
                .transpose()
                .map_err(Error::Book);
        }
        // The standalone profile supplies only commands.
        match inputs.next() {
            Some(Event::Command(key)) => policy
                .dispatch(screen, key, frame)
                .map(Some)
                .map_err(Error::Book),
            #[cfg(feature = "filesystem")]
            Some(_) => Ok(Some((Change::None, Effects::default()))),
            None => Ok(None),
        }
    }

    fn present<D: Display>(
        &mut self,
        screen: &mut ReaderScreen<'_>,
        frame: &mut Frame,
        font: &[u8],
        display: &mut D,
    ) -> Result<(), Error<D::Error, H::Error>> {
        self.draw(screen, frame, font)
            .map_err(|e| Error::Book(EpubError::Layout(e)))?;
        display.present(frame).map_err(Error::Display)?;
        #[cfg(feature = "filesystem")]
        if let Some(lib) = &mut self.library
            && lib.tools.prefs.is_some()
        {
            lib.tools.progress = Some((
                screen.reader().book_id(),
                screen.anchor(),
                screen.reader().progress().book_permille,
            ));
        }
        Ok(())
    }

    fn draw(
        &mut self,
        screen: &mut ReaderScreen<'_>,
        frame: &mut Frame,
        font: &[u8],
    ) -> Result<(), TextError> {
        #[cfg(feature = "bookorbit")]
        if let Some(orbit) = self
            .library
            .as_ref()
            .and_then(|lib| lib.tools.orbit.as_ref())
            && orbit.active()
        {
            return orbit.draw(frame, font);
        }
        #[cfg(feature = "filesystem")]
        if let Some(editor) = self
            .library
            .as_ref()
            .and_then(|lib| lib.tools.active.as_ref())
            .and_then(|a| a.typography.as_ref())
        {
            return editor.draw(screen, frame);
        }
        #[cfg(feature = "filesystem")]
        if let Some(library) = &self.library
            && library.tools.passages.draw(screen, frame, font)?
        {
            return Ok(());
        }
        #[cfg(feature = "filesystem")]
        if let Some(library) = &mut self.library
            && let Some(active) = &mut library.tools.active
            && (active.notes.draw(screen, frame, font)?
                || (library.tools.prefs.is_some()
                    && dictionary::draw(&active.tools, screen.reader(), frame, font)?)
                || active.tools.draw(screen.reader(), frame, font)?)
        {
            return Ok(());
        }
        #[cfg(feature = "filesystem")]
        if self
            .library
            .as_ref()
            .is_some_and(|lib| lib.tools.prefs.is_some())
            && !screen.menu_open()
        {
            screen.index_chapter(64);
        }
        screen.render(frame, font)?;
        #[cfg(feature = "filesystem")]
        if let Some(lib) = &self.library
            && !screen.menu_open()
        {
            screen.reader().underline_links(frame);
            if let Some(p) = lib.tools.prefs {
                p.footer(
                    frame,
                    screen,
                    lib.tools.passages.bookmark(screen.anchor()).is_some(),
                )?;
            }
        }
        Ok(())
    }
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
        let id = book.book_id();
        let saved = host.load(id).map_err(Error::Store)?;
        let size = host
            .load_size(id)
            .map_err(Error::Store)?
            .unwrap_or(self.font_size);
        let mut screen = self
            .size_only(&Rc::new(book), font, &frame, size)
            .map_err(Error::Book)?;
        if let Some(position) = saved {
            screen.restore(position).map_err(Error::Book)?;
        }
        let context = Context {
            host,
            #[cfg(feature = "filesystem")]
            library: None,
        };
        Self::read(
            screen,
            font,
            &mut frame,
            display,
            context,
            commands.into_iter().map(Event::Command),
        )
        .map(|(anchor, _)| anchor)
    }

    fn size_only<'a>(
        self,
        book: &Rc<Publication<'a>>,
        font: &'a [u8],
        frame: &Frame,
        size: u16,
    ) -> Result<ReaderScreen<'a>, EpubError> {
        let open = |size| {
            TextReader::from_publication(book.clone(), 0, font, frame, TextStyle::new(size))
                .map(|reader| ReaderScreen::new(reader, font, size))
        };
        match open(size) {
            Err(EpubError::Layout(TextError::InvalidSize | TextError::PageTooSmall))
                if size != self.font_size =>
            {
                open(self.font_size)
            }
            result => result,
        }
    }

    // Startup has validated the selected copy and restored its screen.
    // Never retry another copy after presenting or consuming input.
    fn read<D: Display, H: Host>(
        mut screen: ReaderScreen<'_>,
        font: &[u8],
        frame: &mut Frame,
        display: &mut D,
        mut context: Context<'_, H>,
        mut inputs: impl Iterator<Item = Event>,
    ) -> Result<(ReadingPosition, End), Error<D::Error, H::Error>> {
        #[cfg(feature = "filesystem")]
        let font = if context
            .library
            .as_ref()
            .is_some_and(|lib| lib.tools.prefs.is_some())
        {
            sinopia_device::typography::SANS
        } else {
            font
        };
        let id = screen.reader().book_id();
        #[cfg(feature = "filesystem")]
        if let Some(library) = &mut context.library {
            library.tools.passages = passages::Passages::load(
                library.tools.root(),
                &mut screen,
                library.tools.prefs.is_some()
                    && frame.format() == sinopia_core::PixelFormat::Gray8
                    && frame.width() >= 900
                    && frame.height() >= 1200,
            );
        }
        context.present(&mut screen, frame, font, display)?;
        let mut shown = screen.anchor();
        context.event(id, shown, Cause::Open);
        let mut session = Session::default();
        let result = (|| {
            while let Some((change, effects)) =
                context.next(&mut inputs, &mut session, &mut screen, frame, font, display)?
            {
                if change == Change::Exit {
                    return Ok((shown, End::Back));
                }
                if effects.refresh != Refresh::None {
                    context.present(&mut screen, frame, font, display)?;
                    shown = screen.anchor();
                }
                for cause in effects.events.into_iter().flatten() {
                    context.event(id, shown, cause);
                }
                if effects.save_position {
                    context.host.save(id, shown).map_err(Error::Store)?;
                }
                if effects.save_settings {
                    context
                        .host
                        .save_size(id, screen.size())
                        .map_err(Error::Store)?;
                    #[cfg(feature = "filesystem")]
                    if let Some(library) = &context.library {
                        (library.save_typography)(library.tools.root(), id, screen.type_draft())
                            .map_err(Error::Store)?;
                    }
                }
            }
            Ok((shown, End::InputEnded))
        })();
        context.host.event(id, shown, Cause::Close);
        result
    }
}
