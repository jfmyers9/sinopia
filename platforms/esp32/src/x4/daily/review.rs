//! The host owns the single in-flight request. No credentials, remote
//! pointers or server text are included in a result or written to the card.
use super::{Button, Event, Frame, Gesture, Path, Result, UI_FONT, connect, draw_list, touch};
use alloc::boxed::Box;
use sinopia_core::ReadingPosition;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Wifi,
    Progress,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    WifiOk,
    Same,
    Ahead,
    Behind,
    Missing,
    Unmapped,
    NoBook,
    Credentials,
    Clock,
    Unavailable,
    Timeout,
    InvalidReply,
    Busy,
}

pub trait Reviewer {
    /// Discovery never receives a form, credentials or book handle.
    fn discovery(&self) -> bool {
        false
    }
    fn start_scan(&mut self) -> core::result::Result<(), Outcome> {
        Err(Outcome::Unavailable)
    }
    /// Publish only after releasing the station. Cancel joins either job.
    fn poll_scan(&mut self) -> Option<core::result::Result<connect::Networks, Outcome>> {
        None
    }

    /// Require the private peer field only on the native tunnel profile.
    fn tailnet(&self) -> bool {
        false
    }
    /// Consume a changed approval link exactly once. Empty clears the
    /// prompt. Never include links in status messages or saved state.
    fn take_login(&mut self) -> Option<alloc::vec::Vec<u8>> {
        None
    }
    /// Move the one-use credentials to a worker. An error leaves no job.
    fn begin(
        &mut self,
        check: Check,
        form: Box<connect::Form>,
        path: &Path,
        position: ReadingPosition,
    ) -> core::result::Result<(), Outcome>;
    /// Return a result only after releasing the file and radio.
    fn poll(&mut self) -> Option<Outcome>;
    /// Synchronously stop all I/O. Drop must provide the same guarantee.
    fn cancel(&mut self);
}

pub(super) fn notice(frame: &mut Frame, result: Option<Outcome>) -> Result<()> {
    use Outcome::*;
    let (title, detail) = match result {
        None => ("Checking…", "Please wait"),
        Some(WifiOk) => ("Wi-Fi test", "Address obtained"),
        Some(Same) => ("BookOrbit", "Same passage"),
        Some(Ahead) => ("BookOrbit", "Server is ahead"),
        Some(Behind) => ("BookOrbit", "Reader is ahead"),
        Some(Missing) => ("BookOrbit", "No remote save"),
        Some(Unmapped) => ("BookOrbit", "No exact match"),
        Some(NoBook) => ("Check failed", "Check EPUB"),
        Some(Credentials) => ("Sign-in failed", "Check login"),
        Some(Clock) => ("Check failed", "Check UTC time"),
        Some(Unavailable) => ("No connection", "Check network"),
        Some(Timeout) => ("Timed out", "Try again later"),
        Some(InvalidReply) => ("Check failed", "Invalid response"),
        Some(Busy) => ("Check failed", "Reader busy"),
    };
    frame.clear();
    let action = if result.is_some() {
        "Resume reading"
    } else {
        "Cancel"
    };
    draw_list(frame, UI_FONT, title, &[detail, action], 1)?;
    Ok(())
}

pub(super) fn dismiss(frame: &Frame, event: Event) -> bool {
    match event {
        Event::Button(Button::Middle | Button::HoldMiddle) => true,
        Event::Touch(Gesture::Tap(x, y)) => touch::list_row(frame, 2, x, y) == Some(1),
        _ => false,
    }
}
