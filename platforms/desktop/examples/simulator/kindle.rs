use super::{Device, Key};
use sinopia_core::{Display, PixelFormat, controls::Command};
use sinopia_kindle::{Error, Event, PW5, PW6, filesystem::Library};
use sinopia_reader::Limits;
use std::{io, path::Path};

#[cfg(test)]
mod tests;

fn input(key: Key) -> Event {
    Event::Command(match key {
        Key::Touch(gesture) => return Event::Touch(gesture),
        Key::Text(_) | Key::Erase | Key::Connect => unreachable!("handled by the simulator host"),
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
    #[cfg(feature = "networking")]
    library.set_shelf_hints(&sinopia_kindle::filesystem::ShelfHints {
        shortcut: "C BookOrbit",
        navigation: "Tap to open  ·  Hold for actions  ·  Swipe to move",
        actions: "↑↓ Move   Enter Select   Esc Back to shelf",
        empty_detail: "Use BookOrbit to browse and download books.",
        empty_footer: "Esc Exit",
    });
    // Library waits for display acknowledgement before committing each turn.
    library
        .run_inputs(
            profile,
            sinopia_fonts::SERIF,
            &limits,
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
