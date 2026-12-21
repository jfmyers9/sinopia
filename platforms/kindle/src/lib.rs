//! Synchronous Paperwhite simulator. The caller owns I/O and the input source.
#![no_std]

extern crate alloc;
#[cfg(feature = "filesystem")]
extern crate std;

#[cfg(feature = "filesystem")]
pub mod filesystem;
#[cfg(feature = "filesystem")]
mod tools;

use alloc::rc::Rc;
use core::fmt;
use sinopia_core::{
    BookId, Display, EpubError, Frame, FrameError, ProgressStore, Publication, ReadAt,
    ReadingPosition, TextError, TextReader, TextStyle,
    controls::{Cause, Change, Command, ReaderScreen, TypeCatalog, TypeSettings},
};
use sinopia_reader::{Effects, Limits, Refresh, Session};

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

    fn next(
        &mut self,
        commands: &mut impl Iterator<Item = Command>,
        policy: &mut Session,
        screen: &mut ReaderScreen<'_>,
        frame: &Frame,
        _font: &[u8],
    ) -> Result<Option<(Change, Effects)>, EpubError> {
        #[cfg(feature = "filesystem")]
        if let Some(library) = &mut self.library
            && let Some(active) = &mut library.tools.active
        {
            return active.next(commands, screen, frame, _font);
        }
        commands
            .next()
            .map(|key| policy.dispatch(screen, key, frame))
            .transpose()
    }

    fn draw(
        &mut self,
        screen: &ReaderScreen<'_>,
        frame: &mut Frame,
        font: &[u8],
    ) -> Result<(), TextError> {
        #[cfg(feature = "filesystem")]
        if let Some(library) = &self.library
            && let Some(active) = &library.tools.active
            && active.tools.draw(screen.reader(), frame, font)?
        {
            return Ok(());
        }
        screen.render(frame, font)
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
        let context = Context {
            host,
            #[cfg(feature = "filesystem")]
            library: None,
        };
        self.read(book, font, &mut frame, display, context, commands)
            .map(|(anchor, _)| anchor)
    }

    fn screen<'a>(
        self,
        book: Publication<'a>,
        primary: &'a [u8],
        frame: &Frame,
        legacy_size: u16,
        typography: Option<(&'a dyn TypeCatalog, TypeSettings)>,
    ) -> Result<ReaderScreen<'a>, EpubError> {
        let book = Rc::new(book);
        let defaults = |size| TypeSettings {
            font: 0,
            style: TextStyle::new(size),
        };
        let open = |settings: TypeSettings| {
            let bytes = match typography {
                Some((fonts, _)) => fonts
                    .font_bytes(settings.font)
                    .ok_or(EpubError::Layout(TextError::InvalidFont))?,
                None => primary,
            };
            let reader =
                TextReader::from_publication(book.clone(), 0, bytes, frame, settings.style)?;
            Ok(match typography {
                Some((fonts, _)) => ReaderScreen::with_typography(reader, fonts, settings),
                None => ReaderScreen::new(reader, primary, settings.style.font_size),
            })
        };

        // Saved spacing or even the legacy size may not fit a different panel.
        // Retry only layout failures, leaving the stored preferences untouched.
        let legacy = defaults(legacy_size);
        let mut settings = typography.map_or(legacy, |(_, saved)| saved);
        let mut result = open(settings);
        for fallback in [legacy, defaults(self.font_size)] {
            if matches!(result, Err(EpubError::Layout(_))) && settings != fallback {
                settings = fallback;
                result = open(settings);
            }
        }
        result
    }

    // The filesystem shelf hands over its frame and the publication whose
    // identity it just checked. Leave subsequent commands for the shelf.
    fn read<'a, D: Display, H: Host>(
        self,
        book: Publication<'a>,
        font: &'a [u8],
        frame: &mut Frame,
        display: &mut D,
        mut context: Context<'_, H>,
        commands: impl IntoIterator<Item = Command>,
    ) -> Result<(ReadingPosition, End), Error<D::Error, H::Error>> {
        let id = book.book_id();
        let saved = context.host.load(id).map_err(Error::Store)?;
        let size = context
            .host
            .load_size(id)
            .map_err(Error::Store)?
            .unwrap_or(self.font_size);
        #[cfg(feature = "filesystem")]
        let fonts = sinopia_device::typography::Fonts(font);
        #[cfg(feature = "filesystem")]
        let typography = context.library.as_ref().map(|library| {
            let settings = sinopia_device::typography::load(library.tools.root(), id, size);
            (&fonts as &dyn TypeCatalog, settings)
        });
        #[cfg(not(feature = "filesystem"))]
        let typography = None;
        let mut screen = self
            .screen(book, font, frame, size, typography)
            .map_err(Error::Book)?;
        if let Some(position) = saved {
            // A stale position leaves the first readable page in place.
            screen.restore(position).map_err(Error::Book)?;
        }

        let mut present =
            |context: &mut Context<'_, H>, screen: &ReaderScreen<'_>, frame: &mut Frame| {
                context
                    .draw(screen, frame, font)
                    .map_err(|e| Error::Book(EpubError::Layout(e)))?;
                display.present(frame).map_err(Error::Display)
            };
        present(&mut context, &screen, frame)?;
        let mut shown = screen.anchor();
        context.event(id, shown, Cause::Open);
        let mut session = Session::default();
        let result = (|| {
            let mut commands = commands.into_iter();
            while let Some((change, effects)) = context
                .next(&mut commands, &mut session, &mut screen, frame, font)
                .map_err(Error::Book)?
            {
                if change == Change::Exit {
                    return Ok((shown, End::Back));
                }
                if effects.refresh != Refresh::None {
                    present(&mut context, &screen, frame)?;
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
                        (library.save_typography)(library.tools.root(), id, screen.settings())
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

#[cfg(all(test, feature = "filesystem"))]
mod tests {
    use super::*;
    use sinopia_core::View;
    use sinopia_device::typography::{Fonts, SANS};

    #[test]
    fn initial_layout_uses_the_saved_face_or_a_fitting_primary_layout() {
        let primary = include_bytes!("../../desktop/assets/fonts/LiberationSerif-Regular.ttf");
        let fonts = Fonts(primary);
        let epub = || {
            Publication::open(&include_bytes!("../../../examples/the-tide-clock.epub")[..]).unwrap()
        };
        let profile = Profile {
            width: 480,
            height: 800,
            font_size: 24,
        };
        let mut actual = Limits::embedded().frame(480, 800).unwrap();
        let mut expected = Limits::embedded().frame(480, 800).unwrap();
        let saved = TypeSettings {
            font: 1,
            style: TextStyle {
                font_size: 30,
                margin: 47,
                line_gap: 10,
            },
        };
        let screen = profile
            .screen(epub(), primary, &actual, 30, Some((&fonts, saved)))
            .unwrap();
        assert_eq!(screen.settings(), saved);
        screen.render(&mut actual, primary).unwrap();
        TextReader::from_publication(epub().into(), 0, SANS, &expected, saved.style)
            .unwrap()
            .render(&mut expected);
        assert!(actual.pixels() == expected.pixels());

        for (invalid, legacy, fallback) in [
            (TypeSettings { font: 99, ..saved }, 30, 30),
            (
                TypeSettings {
                    style: TextStyle {
                        margin: 240,
                        ..saved.style
                    },
                    ..saved
                },
                30,
                30,
            ),
            (
                TypeSettings {
                    style: TextStyle::new(u16::MAX),
                    ..saved
                },
                u16::MAX,
                24,
            ),
        ] {
            let screen = profile
                .screen(epub(), primary, &actual, legacy, Some((&fonts, invalid)))
                .unwrap();
            assert_eq!(
                screen.settings(),
                TypeSettings {
                    font: 0,
                    style: TextStyle::new(fallback)
                }
            );
        }
    }
}
