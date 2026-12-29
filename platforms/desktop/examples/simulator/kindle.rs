use super::{Device, Key};
use sinopia_core::{Display, PixelFormat, controls::Command};
use sinopia_kindle::{Error, Event, PW5, PW6, Profile, filesystem::Library};
use sinopia_reader::Limits;
use std::{io, path::Path};

#[cfg(test)]
mod tests;

fn input(key: Key) -> Event {
    Event::Command(match key {
        Key::Touch(gesture) => return Event::Touch(gesture),
        Key::Drag(..)
        | Key::Home
        | Key::Idle
        | Key::HoldHome
        | Key::Power
        | Key::Text(_)
        | Key::Erase
        | Key::Connect
        | Key::Sleep
        | Key::Wake => {
            unreachable!("handled by the simulator host")
        }
        Key::Up => Command::Up,
        Key::Down => Command::Down,
        Key::Left => Command::Left,
        Key::Right => Command::Right,
        Key::Select => Command::Select,
        Key::Back => Command::Back,
        Key::Menu => Command::Menu,
    })
}

pub fn run(
    device: Device,
    root: &Path,
    display: &mut impl Display<Error = io::Error>,
    keys: impl Iterator<Item = Key>,
) -> io::Result<()> {
    play(device, root, None, display, keys)
}

#[cfg(feature = "networking")]
pub fn run_book(
    device: Device,
    root: &Path,
    book: &Path,
    display: &mut impl Display<Error = io::Error>,
    keys: impl Iterator<Item = Key>,
) -> io::Result<()> {
    play(device, root, Some(book), display, keys)
}

fn play(
    device: Device,
    root: &Path,
    book: Option<&Path>,
    display: &mut impl Display<Error = io::Error>,
    keys: impl Iterator<Item = Key>,
) -> io::Result<()> {
    let (mut library, profile, limits) = open(device, root, book)?;
    drive(&mut library, profile, &limits, display, keys)
}

fn open(
    device: Device,
    root: &Path,
    book: Option<&Path>,
) -> io::Result<(Library, Profile, Limits)> {
    let profile = match device {
        Device::Pw5 => PW5,
        Device::Pw6 => PW6,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a Paperwhite profile",
            ));
        }
    };
    let limits = Limits {
        format: PixelFormat::Gray8,
        frame_bytes: usize::from(profile.width) * usize::from(profile.height),
        ..Limits::embedded()
    };
    let books = root.join("Books");
    let state = root.join("Sinopia");
    let mut library = match book {
        Some(path) => Library::open_book(&books, &state, path)?,
        None => Library::open(&books, &state)?,
    };
    if std::env::var_os("SINOPIA_TOUCH_UI").is_some() {
        library.enable_touch_ui();
    } else if cfg!(feature = "networking") {
        library.set_shelf_hints(&sinopia_kindle::filesystem::ShelfHints {
            shortcut: "C BookOrbit",
            navigation: "Tap to open  ·  Hold for actions  ·  Swipe to move",
            actions: "↑↓ Move   Enter Select   Esc Back to shelf",
            empty_detail: "Use BookOrbit to browse and download books.",
            empty_footer: "Esc Exit",
        });
    }
    Ok((library, profile, limits))
}

fn drive(
    library: &mut Library,
    profile: Profile,
    limits: &Limits,
    display: &mut impl Display<Error = io::Error>,
    keys: impl Iterator<Item = Key>,
) -> io::Result<()> {
    // Library waits for display acknowledgement before committing each turn.
    library
        .run_inputs(
            profile,
            sinopia_fonts::SERIF,
            limits,
            display,
            keys.map(input),
        )
        .map_err(|error| match error {
            Error::Display(error) | Error::Store(error) => error,
            Error::Book(error) => io::Error::new(io::ErrorKind::InvalidData, error),
            Error::Frame(error) => io::Error::other(error),
        })?;
    Ok(())
}

#[cfg(feature = "networking")]
pub(super) fn read_book<D: Display<Error = io::Error>>(
    device: Device,
    root: &Path,
    book: &Path,
    display: &mut D,
    mut keys: impl Iterator<Item = Key>,
    on_shelf: impl FnOnce(&mut D, &mut dyn Iterator<Item = Key>) -> io::Result<bool>,
) -> io::Result<()> {
    use sinopia_core::{
        Frame,
        controls::Cause,
        touch::{self, PageAction},
    };
    use std::{cell::Cell, rc::Rc};

    // A library and an overlay both emit Hidden. Pair that acknowledged
    // event with the command that presented the frame. Back from a modal
    // emits Shown instead, and therefore cannot end sync.
    #[derive(Clone, Copy)]
    enum Transition {
        Idle,
        Input(Key),
        Leaving,
        Shelf,
    }
    struct Watch<'a, D>(&'a mut D, &'a Cell<Transition>);
    impl<D: Display<Error = io::Error>> Display for Watch<'_, D> {
        type Error = io::Error;
        fn present(&mut self, frame: &Frame) -> io::Result<()> {
            self.0.present(frame)?;
            let leaving = match self.1.get() {
                Transition::Input(Key::Back) => true,
                Transition::Input(Key::Touch(g)) => {
                    touch::page(frame, g) == Some(PageAction::Library)
                }
                _ => false,
            };
            self.1.set(if leaving {
                Transition::Leaving
            } else {
                Transition::Idle
            });
            Ok(())
        }
    }

    let (mut library, profile, limits) = open(device, root, Some(book))?;
    let state = Rc::new(Cell::new(Transition::Idle));
    let observed = state.clone();
    library.on_event(move |_, _, cause| {
        if cause == Cause::Hidden && matches!(observed.get(), Transition::Leaving) {
            observed.set(Transition::Shelf);
        }
    });
    let reading = std::iter::from_fn(|| {
        if matches!(state.get(), Transition::Shelf) {
            return None;
        }
        let key = keys.next()?;
        state.set(Transition::Input(key));
        Some(key)
    });
    drive(
        &mut library,
        profile,
        &limits,
        &mut Watch(display, &state),
        reading,
    )?;
    if matches!(state.get(), Transition::Shelf) && on_shelf(display, &mut keys)? {
        // The original Library still owns its exact cursor, now offline.
        drive(&mut library, profile, &limits, display, keys)?;
    }
    Ok(())
}
