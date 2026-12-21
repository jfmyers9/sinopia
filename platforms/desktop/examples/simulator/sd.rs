//! Both profiles use the production SD reader and its three-button controls.
use super::{Device, Display, Key};
use sinopia_core::{Frame, Input};
use sinopia_esp32::{
    sdcard::Session,
    waveshare::{Button, render_screen},
};
use sinopia_reader::Limits;
use std::{io, path::Path};

fn button(key: Key) -> Button {
    match key {
        Key::Text(_) | Key::Erase | Key::Connect => unreachable!("handled by the simulator host"),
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
        Device::X4Pro => (480, 800),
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
    let session = Session::open(Some(root), &frame, |_| {}).map_err(sd_error)?;
    // A firmware fallback to the flash sample would hide a failed card import.
    if session.path().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "No readable EPUB on the virtual SD card",
        ));
    }
    read(session, frame, display, keys)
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
    let frame = framebuffer(device)?;
    let session = Session::open_book(root, book, &frame).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Cannot open the selected card EPUB",
        )
    })?;
    read(session, frame, display, keys)
}

fn read(
    mut session: Session<'_>,
    mut frame: Frame,
    display: &mut impl Display<Error = io::Error>,
    keys: impl Iterator<Item = Key>,
) -> io::Result<()> {
    render_screen(session.screen(), &mut frame).map_err(io::Error::other)?;
    display.present(&frame)?;
    session.presented();

    for key in keys {
        session
            .press(&mut frame, display, button(key))
            .map_err(sd_error)?;
        // next() can block waiting for a window gesture. Finish bounded
        // dictionary batches first. Session presents only the final result.
        while session.tools().loading() {
            session.poll_tools(&mut frame, display).map_err(sd_error)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
