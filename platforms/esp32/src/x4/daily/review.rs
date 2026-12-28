//! The host owns the single in-flight request. No credentials, remote
//! pointers or server text are included in a result.
use super::{Button, Event, Frame, Gesture, Path, Result, UI_FONT, connect};
pub(super) mod screen;
use alloc::boxed::Box;
use screen::{Screen, Target};
use sinopia_core::{BookId, ReadingPosition};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Wifi,
    Account,
    Tailscale,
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
    AccountOk,
    SignedIn,
    Restore(ReadingPosition),
    Published,
    TimeSent,
    TimeMore,
    TimePending,
    TimeUnmatched,
    TimeUnsupported,
    TimeEmpty,
    TimeStorage,
    Changed,
    Unverified,
    SaveFailed,
    Same,
    Ahead,
    Behind,
    /// No server record. An explicit first upload may be offered.
    Missing,
    /// Existing record with no usable pointer field. Never offer an upload.
    MissingPointer,
    /// The server position cannot be mapped to this copy.
    Unmapped,
    LocalUnmapped,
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
    TailnetTimeout,
    InvalidReply,
    Busy,
}

pub trait Reviewer {
    fn supports_reading_time(&self) -> bool {
        false
    }
    #[cfg(feature = "catalog")]
    fn send_time(
        &mut self,
        _form: Box<connect::Form>,
        _root: &Path,
        _path: &Path,
        _book: BookId,
    ) -> core::result::Result<(), Outcome> {
        Err(Outcome::Unavailable)
    }
    #[cfg(feature = "catalog")]
    fn start_catalog(
        &mut self,
        _form: Box<connect::Form>,
        _path: alloc::string::String,
        _epub: bool,
        _root: &Path,
    ) -> core::result::Result<(), Outcome> {
        Err(Outcome::Unavailable)
    }
    #[cfg(feature = "catalog")]
    fn poll_catalog(&mut self) -> Option<super::catalog::Reply> {
        None
    }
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
    /// The held review's exact mapped position. A percentage alone is never
    /// a position and must not enable either transfer.
    fn server_position(&self) -> Option<ReadingPosition> {
        None
    }
    /// Local book excerpts for the held comparison, in reader, server
    /// order. Never supply server response text or credentials here.
    fn passages(&self) -> Option<(&str, Option<&str>)> {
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
        SignedIn => "Signed in.",
        AccountOk => "Login verified.",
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
        TailnetTimeout => "Tailscale timed out. Try again.",
        InvalidReply => "Unexpected reply. Check the provider.",
        Busy => "Reader busy. Try again.",
        _ => return None,
    })
}

/// The worker owns the connection. Keep only UI state while it runs,
/// never an approval URL or a second copy of the credentials.
pub(super) struct Pending {
    pub confirmed: Option<Transfer>,
    pub(super) login_visible: bool,
    pub(super) sending_time: bool,
    guard_select: bool,
}

impl Pending {
    pub fn new(confirmed: Option<Transfer>, event: Event) -> Self {
        Self {
            confirmed,
            login_visible: false,
            sending_time: false,
            // A queued copy of the key that submitted the operation must
            // not immediately activate Cancel on the replacement screen.
            guard_select: event == Event::Button(Button::Middle),
        }
    }

    pub fn draw(&self, frame: &mut Frame) -> Result<()> {
        if self.sending_time {
            return status(
                frame,
                "Sending reading time…",
                "Your position stays the same.",
                "Cancel",
            );
        }
        let (title, detail) = match self.confirmed {
            None => ("Checking…", "This may take a minute."),
            Some(Transfer::Restore) => ("Updating this reader…", "Checking the server position."),
            Some(Transfer::Publish | Transfer::SetNow) => (
                "Updating the server…",
                "Checking that your position is saved.",
            ),
        };
        status(frame, title, detail, "Cancel")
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

fn status(frame: &mut Frame, title: &str, detail: &str, button: &str) -> Result<()> {
    let mut page = Screen::new(frame, "KOReader Sync")?;
    page.center(270, 35, title)?;
    page.center(335, 24, detail)?;
    page.button(Target::Dismiss, button, true)
}

pub(super) fn notice(frame: &mut Frame, result: Outcome) -> Result<()> {
    use Outcome::*;
    let (title, detail) = match result {
        Restore(_) => ("Couldn’t open position", "Check the book on this reader."),
        TimeUnmatched => ("Book not matched", "Time kept. Check the EPUB."),
        TimeUnsupported => ("Time sync unavailable", "Check the BookOrbit version."),
        TimeSent => ("Reading time sent", "BookOrbit confirmed this batch."),
        TimeMore => ("More time to send", "Send again for the next batch."),
        TimeEmpty => ("No queued time", "Only dated intervals can sync."),
        TimePending => ("Time still queued", "Retry later. Duplicates are safe."),
        TimeStorage => ("Check the SD card", "Cannot update the time queue."),
        Published => ("Server updated", "Position verified."),
        Changed => ("Position changed", "Check again before syncing."),
        Unverified => ("Send uncertain", "Check progress before trying again."),
        SaveFailed => ("Couldn’t save position", "Check the SD card."),
        SignedIn => ("Signed in", "Tailscale"),
        AccountOk => ("Login verified", "KOReader Sync"),
        WifiOk => ("Wi-Fi connected", "Ready to check progress."),
        Same => ("In sync", "Both positions match."),
        Ahead => ("The server is ahead", "Your position here is unchanged."),
        Behind => ("This reader is ahead", "Your position here is unchanged."),
        Missing => ("No server save", "This book has no save on the server."),
        MissingPointer => ("No server passage", "The save has no exact position."),
        Unmapped => ("Position not found", "Neither save changed."),
        LocalUnmapped => ("Can’t sync this page", "Turn a page and check again."),
        NoBook => ("Book unavailable", "Check the book on this reader."),
        Credentials => ("Sign-in failed", "Check your username and password."),
        Clock => ("Time sync failed", "Check your connection and try again."),
        Peer => ("Server not found", "Check the Tailscale server name."),
        Identity => (
            "Tailscale sign-in failed",
            "Couldn’t save the device identity.",
        ),
        TailnetLogin => ("Tailscale sign-in failed", "Try signing in again."),
        Tunnel => ("Tailscale unavailable", "Couldn’t reach the server."),
        SecureConnection => ("Connection failed", "Couldn’t connect securely."),
        Certificate => ("Untrusted certificate", "Check the server address."),
        Transfer => ("Sync failed", "Check the server and try again."),
        Disconnect => ("Tailscale is still running", "Restart this reader."),
        Unavailable => ("Connection failed", "Check Wi-Fi and the server address."),
        Timeout => ("Connection timed out", "Check your network and try again."),
        TailnetTimeout => ("Tailscale timed out", "Check your network and try again."),
        InvalidReply => ("Unexpected response", "Check your sync settings."),
        Busy => ("Reader busy", "Try again in a moment."),
    };
    status(frame, title, detail, "Resume reading")
}

pub(super) fn dismiss(frame: &Frame, event: Event) -> bool {
    match event {
        Event::Button(Button::Middle | Button::HoldMiddle) => true,
        Event::Touch(Gesture::Tap(x, y)) => {
            screen::portrait(frame) && Target::Dismiss.contains(x, y)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
