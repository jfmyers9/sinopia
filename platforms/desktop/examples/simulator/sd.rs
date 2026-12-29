//! Both profiles use the production SD reader and its three-button controls.
pub(super) mod x4;
use super::{Device, Display, Key};
use sinopia_core::{Frame, Input};
use sinopia_esp32::{
    sdcard::{Session, ShelfLabels},
    waveshare::{Button, render_screen},
};
use sinopia_reader::Limits;
use std::{io, path::Path};

#[cfg(feature = "networking")]
const SHELF: ShelfLabels = ShelfLabels {
    daily: false,
    browse: "C BookOrbit · Tap to open · Hold for actions",
    // In landscape the actions panel overlaps the middle of the footer.
    actions: "Esc back",
    empty: "C BookOrbit · Esc back",
    scan_error: "Cannot read page · C BookOrbit · Esc back",
    open_error: "Cannot open book · C BookOrbit · Esc back",
};

#[cfg(not(feature = "networking"))]
const SHELF: ShelfLabels = ShelfLabels::BUTTONS;

fn button(key: Key) -> Button {
    match key {
        Key::Touch(_) | Key::Drag(..) => unreachable!("route gestures before buttons"),
        Key::Home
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
        Key::Up | Key::Left => Button::Page(Input::Previous),
        Key::Down | Key::Right => Button::Page(Input::Next),
        Key::Select => Button::Middle,
        Key::Back => Button::HoldMiddle,
        Key::Menu => Button::Tools,
    }
}

// Session boxes both reader and display errors. Preserve a window's original
// cancellation or presentation error through the simulator's I/O interface.
fn sd_error(error: Box<dyn std::error::Error>) -> io::Error {
    match error.downcast::<io::Error>() {
        Ok(error) => *error,
        Err(error) => io::Error::other(error.to_string()),
    }
}

fn framebuffer(device: Device) -> io::Result<Frame> {
    let (width, height) = match device {
        Device::X4Pro | Device::X4Daily => (480, 800),
        Device::Waveshare => (800, 480),
        Device::Pw5 | Device::Pw6 => return Err(io::ErrorKind::InvalidInput.into()),
    };
    Limits::embedded()
        .frame(width, height)
        .map_err(io::Error::other)
}

pub fn run(
    device: Device,
    root: &Path,
    display: &mut impl Display<Error = io::Error>,
    keys: impl Iterator<Item = Key>,
) -> io::Result<()> {
    let frame = framebuffer(device)?;
    // An initialized card may have had its last book removed. Check for a
    // published EPUB before firmware discovery can load the flash sample.
    #[cfg(feature = "networking")]
    if sinopia_storage::library::EpubFiles::open(&root.join("Books"))?
        .next()
        .transpose()?
        .is_none()
    {
        use sinopia_core::controls::{LibraryRow, draw_library};

        let mut frame = frame;
        let row = LibraryRow {
            title: "Your library is empty",
            detail: "Use BookOrbit or add an EPUB to Books.",
            status: "",
        };
        draw_library(
            &mut frame,
            sinopia_fonts::SERIF,
            &[row],
            None,
            "",
            "C BookOrbit    ·    Q quit",
        )
        .map_err(io::Error::other)?;
        display.present(&frame)?;
        // No reader to return to. Connect and quit both end this iterator.
        keys.for_each(drop);
        return Ok(());
    }
    let session = Session::open(Some(root), &frame, |_| {}).map_err(sd_error)?;
    // A firmware fallback to the flash sample would hide a failed card import.
    if session.path().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "No readable EPUB on the virtual SD card",
        ));
    }
    read(device, session, frame, display, keys, None)
}

/// Connect has closed the previous session. Read the current save from
/// disk even if the reviewed book was already the last displayed book.
#[cfg(feature = "networking")]
pub fn run_book(
    device: Device,
    root: &Path,
    book: &Path,
    display: &mut impl Display<Error = io::Error>,
    keys: impl Iterator<Item = Key>,
) -> io::Result<()> {
    read_book(device, root, book, display, keys, None)
}

#[cfg(feature = "networking")]
pub(super) fn read_book<D: Display<Error = io::Error>>(
    device: Device,
    root: &Path,
    book: &Path,
    display: &mut D,
    keys: impl Iterator<Item = Key>,
    on_shelf: Option<ShelfReturn<'_, D>>,
) -> io::Result<()> {
    let frame = framebuffer(device)?;
    let session = Session::open_book(root, book, &frame).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Cannot open the selected card EPUB",
        )
    })?;
    read(device, session, frame, display, keys, on_shelf)
}

type ShelfReturn<'a, D> =
    &'a mut dyn FnMut(&mut D, &mut dyn Iterator<Item = Key>) -> io::Result<bool>;

fn read<D: Display<Error = io::Error>>(
    device: Device,
    mut session: Session<'_>,
    mut frame: Frame,
    display: &mut D,
    mut keys: impl Iterator<Item = Key>,
    mut on_shelf: Option<ShelfReturn<'_, D>>,
) -> io::Result<()> {
    if device == Device::X4Pro {
        return x4::read(session, frame, display, keys, on_shelf);
    }
    render_screen(session.screen(), &mut frame).map_err(io::Error::other)?;
    display.present(&frame)?;
    session.presented();

    while let Some(key) = keys.next() {
        match key {
            Key::Touch(gesture) => session.touch(&mut frame, display, gesture, &SHELF),
            _ => session.press_with_shelf_labels(&mut frame, display, button(key), &SHELF),
        }
        .map_err(sd_error)?;
        // next() can block waiting for a window gesture. Finish bounded
        // dictionary batches first. Session presents only the final result.
        while session.tools().loading() {
            session.poll_tools(&mut frame, display).map_err(sd_error)?;
        }
        // Back from a modal never reaches this boundary. Stop before the
        // next input can open a different book, with the reader hidden.
        if session.library_open()
            && let Some(finish) = on_shelf.take()
        {
            if !finish(display, &mut keys)? {
                break;
            }
            display.present(&frame)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
