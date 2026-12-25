//! The host owns the single in-flight request. No credentials, remote
//! pointers or server text are included in a result.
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
    Peer,
    Unavailable,
    Timeout,
    InvalidReply,
    Busy,
}

pub trait Reviewer {
    /// Only a physical reader can offer device-specific obfuscation.
    /// This identifier is public. It is never a secret or proof of identity.
    fn profile_device(&self) -> Option<[u8; 6]> {
        None
    }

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

    /// Allow short MagicDNS names only on the native tunnel profile.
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
    /// Reuse the same masked form only while correcting a check or
    /// returning from a Wi-Fi test. No copy survives leaving setup.
    fn take_form(&mut self) -> Option<Box<connect::Form>> {
        None
    }
    /// Synchronously stop all I/O. Drop must provide the same guarantee.
    fn cancel(&mut self);
}

pub(super) fn correction(result: Outcome) -> Option<&'static str> {
    use Outcome::*;
    Some(match result {
        WifiOk => "Wi-Fi connected. Ready to check progress.",
        Credentials => "Sign-in failed. Check your sync login.",
        Clock => "Time sync failed. Retry Check progress.",
        Peer => "No Tailscale match. Check server name.",
        Unavailable => "Connection failed. Check Wi-Fi and server.",
        Timeout => "Timed out. Check the network and retry.",
        InvalidReply => "Unexpected reply. Check the provider.",
        Busy => "Reader busy. Try again.",
        _ => return None,
    })
}

pub(super) fn notice(frame: &mut Frame, result: Option<Outcome>) -> Result<()> {
    use Outcome::*;
    let (title, detail) = match result {
        None => ("Checking…", "Please wait"),
        Some(WifiOk) => ("Wi-Fi test", "Address obtained"),
        Some(Same) => ("KOReader Sync", "Same passage"),
        Some(Ahead) => ("KOReader Sync", "Server is ahead"),
        Some(Behind) => ("KOReader Sync", "Reader is ahead"),
        Some(Missing) => ("KOReader Sync", "No remote save"),
        Some(Unmapped) => ("KOReader Sync", "No exact match"),
        Some(NoBook) => ("Check failed", "Check EPUB"),
        Some(Credentials) => ("Sign-in failed", "Check login"),
        Some(Clock) => ("Time sync failed", "Try again later"),
        Some(Peer) => ("No match", "Check server"),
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
