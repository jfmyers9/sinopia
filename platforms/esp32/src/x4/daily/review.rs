//! The host owns the single in-flight request. No credentials, remote
//! pointers or server text are included in a result.
use super::{Button, Event, Frame, Gesture, Path, Result, UI_FONT, connect, draw_list, touch};
use alloc::boxed::Box;
use sinopia_core::{BookId, ReadingPosition};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Wifi,
    Progress,
}

/// A single direction confirmed for the current exact review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    Restore,
    Publish,
    SetNow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    WifiOk,
    Restore(ReadingPosition),
    Published,
    Changed,
    Unverified,
    SaveFailed,
    Same,
    Ahead,
    Behind,
    Missing,
    Unmapped,
    NoBook,
    Credentials,
    Clock,
    Peer,
    TailnetLogin,
    Tunnel,
    SecureConnection,
    Certificate,
    Transfer,
    Disconnect,
    Identity,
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

    fn persistent_tailnet(&self) -> bool {
        false
    }
    fn forget_tailnet(&mut self) -> bool {
        false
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
    /// Include the acknowledged book identity for transfer-capable hosts.
    fn begin_at(
        &mut self,
        check: Check,
        form: Box<connect::Form>,
        path: &Path,
        book: BookId,
        position: ReadingPosition,
    ) -> core::result::Result<(), Outcome> {
        let _ = book;
        self.begin(check, form, path, position)
    }
    /// Some only while a single-use exact review is held. The host keeps
    /// the form until confirmation or cancel, never an active connection.
    fn upload(&self) -> Option<Transfer> {
        None
    }
    fn confirm(
        &mut self,
        action: Transfer,
        path: &Path,
        book: BookId,
        position: ReadingPosition,
    ) -> core::result::Result<(), Outcome> {
        let _ = (action, path, book, position);
        Err(Outcome::Changed)
    }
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
        Identity => "Cannot save Tailscale identity.",
        TailnetLogin => "Tailscale sign-in failed. Try again.",
        Tunnel => "Tailscale found server. Route failed.",
        SecureConnection => "Server found. HTTPS connection failed.",
        Certificate => "Server certificate not trusted.",
        Transfer => "HTTPS connected. Progress check failed.",
        Disconnect => "Tailscale could not stop. Restart.",
        Unavailable => "Connection failed. Check Wi-Fi and server.",
        Timeout => "Timed out. Check the network and retry.",
        InvalidReply => "Unexpected reply. Check the provider.",
        Busy => "Reader busy. Try again.",
        _ => return None,
    })
}

/// The worker owns the connection. Keep only UI state while it runs,
/// never an approval URL or a second copy of the credentials.
pub(super) struct Pending {
    pub confirmed: Option<Transfer>,
    login_visible: bool,
    guard_select: bool,
}

impl Pending {
    pub fn new(confirmed: Option<Transfer>, event: Event) -> Self {
        Self {
            confirmed,
            login_visible: false,
            // A queued copy of the key that submitted the operation must
            // not immediately activate Cancel on the replacement screen.
            guard_select: event == Event::Button(Button::Middle),
        }
    }

    pub fn draw(&self, frame: &mut Frame) -> Result<()> {
        let title = match self.confirmed {
            None => "Checking…",
            Some(Transfer::Restore) => "Restoring…",
            Some(Transfer::Publish | Transfer::SetNow) => "Sending…",
        };
        // draw_list only clears its own bounds. Erase any larger
        // confirmation dialog or private approval link first.
        frame.clear();
        draw_list(frame, UI_FONT, title, &["Please wait", "Cancel"], 1)?;
        Ok(())
    }

    pub fn should_cancel(&self, frame: &Frame, event: Event) -> bool {
        !(self.guard_select && event == Event::Button(Button::Middle)) && dismiss(frame, event)
    }

    /// take_login signals changed links only. Empty notifications can
    /// arrive even if the preceding approval finished between two polls.
    pub fn update(&mut self, frame: &mut Frame, worker: &mut dyn Reviewer) -> Result<bool> {
        self.guard_select = false;
        let Some(mut link) = worker.take_login() else {
            return Ok(false);
        };
        if link.is_empty() {
            if !self.login_visible {
                return Ok(false);
            }
            self.draw(frame)?;
            self.login_visible = false;
        } else {
            let drawn = connect::draw_login(frame, core::str::from_utf8(&link).unwrap_or_default());
            link.fill(0);
            drawn?;
            self.login_visible = true;
        }
        Ok(true)
    }
}

pub(super) fn notice(frame: &mut Frame, result: Outcome) -> Result<()> {
    use Outcome::*;
    let (title, detail) = match result {
        Restore(_) => ("Restore failed", "Check book"),
        Published => ("Progress sent", "Server verified"),
        Changed => ("Check again", "Progress changed"),
        Unverified => ("Send uncertain", "Check again"),
        SaveFailed => ("Restore failed", "Check SD card"),
        WifiOk => ("Wi-Fi test", "Address obtained"),
        Same => ("KOReader Sync", "Same passage"),
        Ahead => ("KOReader Sync", "Server is ahead"),
        Behind => ("KOReader Sync", "Reader is ahead"),
        Missing => ("KOReader Sync", "No remote save"),
        Unmapped => ("KOReader Sync", "No exact match"),
        NoBook => ("Check failed", "Check EPUB"),
        Credentials => ("Sign-in failed", "Check login"),
        Clock => ("Time sync failed", "Try again later"),
        Peer => ("No match", "Check server"),
        Identity => ("Tailscale", "Storage error"),
        TailnetLogin => ("Tailscale", "Sign-in failed"),
        Tunnel => ("Tailscale", "Route failed"),
        SecureConnection => ("HTTPS failed", "Check server"),
        Certificate => ("HTTPS failed", "Untrusted server"),
        Transfer => ("Check failed", "Transfer failed"),
        Disconnect => ("Tailscale", "Restart reader"),
        Unavailable => ("No connection", "Check network"),
        Timeout => ("Timed out", "Try again later"),
        InvalidReply => ("Check failed", "Invalid response"),
        Busy => ("Check failed", "Reader busy"),
    };
    frame.clear();
    draw_list(frame, UI_FONT, title, &[detail, "Resume reading"], 1)?;
    Ok(())
}

pub(super) fn dismiss(frame: &Frame, event: Event) -> bool {
    match event {
        Event::Button(Button::Middle | Button::HoldMiddle) => true,
        Event::Touch(Gesture::Tap(x, y)) => touch::list_row(frame, 2, x, y) == Some(1),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
