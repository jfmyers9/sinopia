use super::{Device, Key};
use sinopia_core::{Display, PixelFormat, controls::Command};
use sinopia_kindle::{Error, PW5, PW6, filesystem::Library};
use sinopia_reader::Limits;
use std::{io, path::Path};

#[cfg(test)]
mod tests;

fn command(key: Key) -> Command {
    match key {
        Key::Touch(_) => unreachable!("route gestures before buttons"),
        Key::Text(_) | Key::Erase | Key::Connect => unreachable!("handled by the simulator host"),
        Key::Up => Command::Up,
        Key::Down => Command::Down,
        Key::Left => Command::Left,
        Key::Right => Command::Right,
        Key::Select => Command::Select,
        Key::Back => Command::Back,
        Key::Menu => Command::Menu,
    }
}

pub fn run(
    device: Device,
    root: &Path,
    display: &mut impl Display<Error = io::Error>,
    keys: impl Iterator<Item = Key>,
) -> io::Result<()> {
    let keys = keys.filter(|k| !matches!(k, Key::Touch(_)));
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
    let keys = keys.filter(|k| !matches!(k, Key::Touch(_)));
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
        navigation: "↑↓ Move   Enter Open   M Actions   Esc Exit",
        actions: "↑↓ Move   Enter Select   Esc Back to shelf",
        empty_detail: "Press C to browse and download books.",
        empty_footer: "Esc Exit",
    });
    // Library waits for display acknowledgement before committing each turn.
    library
        .run(
            profile,
            sinopia_fonts::SERIF,
            &limits,
            display,
            keys.map(command),
        )
        .map_err(|error| match error {
            Error::Display(error) | Error::Store(error) => error,
            Error::Book(error) => io::Error::new(io::ErrorKind::InvalidData, error),
            Error::Frame(error) => io::Error::other(error),
        })?;
    Ok(())
}
