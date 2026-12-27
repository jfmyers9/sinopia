//! Portable application policy. Hosts supply I/O and timestamps and decide
//! when to run the next batch of work. Session state and quotas are
//! allocation-free. Document, frame and optional service buffers are separate.
#![no_std]

pub mod app;
pub mod history;
#[cfg(feature = "references")]
pub mod notes;

#[cfg(feature = "opds")]
pub mod opds;
#[cfg(feature = "sync")]
pub mod sync;

use sinopia_core::{
    EpubError, EpubLimits, Frame, FrameError, PixelFormat, TextReader,
    controls::{Cause, Change, Command, ReaderScreen},
};

/// Why a view needs presenting. A panel driver can always use a full refresh.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Refresh {
    #[default]
    None,
    Overlay,
    Page,
    Layout,
}

/// Apply these requests only after the operation succeeds. An adapter that
/// requires display acknowledgement can delay persistence until presentation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[must_use]
pub struct Effects {
    pub refresh: Refresh,
    pub save_position: bool,
    pub save_settings: bool,
    /// At most two events, in order (reflow followed by return to reading).
    pub events: [Option<Cause>; 2],
}

#[derive(Default, Debug, PartialEq, Eq)]
enum Phase {
    // Hosts can dispatch a command before acknowledging the first frame.
    #[default]
    Ready,
    Open,
    Suspended,
    Closed,
}

/// One reading surface. An overlay, window occlusion and suspension can
/// overlap. The host retains the last successfully presented anchor.
#[derive(Default, Debug)]
pub struct Session {
    overlay: bool,
    occluded: bool,
    phase: Phase,
}

impl Session {
    /// Forward only the returned host event to the reading clock. Acknowledge
    /// Open and Resume after successful presentation. Close ends this session
    /// even while suspended. Construct a fresh session for a different book.
    /// Reader operations produce their own events through Effects.
    #[must_use]
    pub fn lifecycle(&mut self, cause: Cause) -> Option<Cause> {
        self.phase = match (&self.phase, cause) {
            (Phase::Ready, Cause::Open) => Phase::Open,
            (Phase::Open, Cause::Suspend) => Phase::Suspended,
            (Phase::Suspended, Cause::Resume) => Phase::Open,
            (Phase::Open | Phase::Suspended, Cause::Close) => Phase::Closed,
            (Phase::Open | Phase::Suspended, Cause::Hidden | Cause::Shown) => {
                return self.set_occluded(cause == Cause::Hidden);
            }
            _ => return None,
        };
        Some(cause)
    }

    /// Applies to both page and modal commands. Hosts still choose which
    /// input to deliver when a window is obscured.
    pub fn accepts_input(&self) -> bool {
        matches!(self.phase, Phase::Ready | Phase::Open)
    }

    pub fn visible(&self) -> bool {
        self.accepts_input() && !self.obscured()
    }

    pub fn occluded(&self) -> bool {
        self.occluded
    }

    // Hidden/Shown describe the surface independently of Suspend/Resume.
    // Otherwise a window covered during sleep would start timing on wake.
    fn obscured(&self) -> bool {
        self.overlay || self.occluded
    }

    fn visibility(&self, was_obscured: bool) -> Option<Cause> {
        match (was_obscured, self.obscured()) {
            (false, true) => Some(Cause::Hidden),
            (true, false) => Some(Cause::Shown),
            _ => None,
        }
    }

    pub fn set_occluded(&mut self, hidden: bool) -> Option<Cause> {
        if self.phase == Phase::Closed {
            return None;
        }
        let was_obscured = self.obscured();
        self.occluded = hidden;
        self.visibility(was_obscured)
    }

    /// Use for reader commands. Hosts with native controls may instead feed
    /// completed transitions to changed() or jumped().
    pub fn dispatch(
        &mut self,
        screen: &mut ReaderScreen<'_>,
        command: Command,
        frame: &Frame,
    ) -> Result<(Change, Effects), EpubError> {
        if !self.accepts_input() {
            return Ok((Change::None, Effects::default()));
        }
        let change = screen.handle(command, frame)?;
        Ok((change, self.changed(change)))
    }

    /// Supply only successful changes. No-op input and failed turns produce
    /// no writes or redraws. A reflow preserves the original source anchor.
    pub fn changed(&mut self, change: Change) -> Effects {
        let mut effects = Effects::default();
        if !self.accepts_input() {
            return effects;
        }
        match change {
            Change::None | Change::Exit => {}
            Change::Turned => return Self::navigation(Cause::Turn),
            Change::Redraw => effects.refresh = Refresh::Overlay,
            Change::Opened | Change::Closed | Change::Reflow => {
                let was_obscured = self.obscured();
                self.overlay = change == Change::Opened;
                if change == Change::Reflow {
                    effects.refresh = Refresh::Layout;
                    effects.save_settings = true;
                    effects.events[0] = Some(Cause::Reflow);
                } else {
                    effects.refresh = Refresh::Overlay;
                }
                let index = usize::from(change == Change::Reflow);
                effects.events[index] = self.visibility(was_obscured);
            }
        }
        effects
    }

    /// Successful explicit navigation, distinct from a page turn or restore.
    pub fn jumped(&self) -> Effects {
        if !self.accepts_input() {
            return Effects::default();
        }
        Self::navigation(Cause::Jump)
    }

    /// Viewport or display-scale change reflowed the book without changing
    /// saved settings or dismissing an open overlay.
    pub fn resized(&self) -> Effects {
        if !self.accepts_input() {
            return Effects::default();
        }
        Effects {
            refresh: Refresh::Layout,
            save_position: false,
            save_settings: false,
            events: [Some(Cause::Reflow), None],
        }
    }

    fn navigation(cause: Cause) -> Effects {
        Effects {
            refresh: Refresh::Page,
            save_position: true,
            events: [Some(cause), None],
            ..Effects::default()
        }
    }
}

/// Host-selected limits for one surface and each indexing batch. Frame
/// capacity covers pixels only. EpubLimits applies separately at book open.
pub struct Limits {
    pub frame_bytes: usize,
    pub format: PixelFormat,
    pub epub: EpubLimits,
    pub pages_per_step: usize,
}

impl Limits {
    pub const fn embedded() -> Self {
        Self {
            frame_bytes: 48_000,
            format: PixelFormat::Mono1,
            epub: EpubLimits::embedded(),
            pages_per_step: 1,
        }
    }

    pub fn frame(&self, width: u16, height: u16) -> Result<Frame, FrameError> {
        Frame::with_format(width, height, self.format, self.frame_bytes)
    }
}

/// Cooperative quota in caller-defined units (pages, records or bytes).
/// It cannot bound a blocking read. Keep each unit small and check external
/// cancellation or time limits between units. Renew by creating a new batch.
#[derive(Debug)]
pub struct WorkBudget {
    remaining: usize,
}

impl WorkBudget {
    pub const fn new(units: usize) -> Self {
        Self { remaining: units }
    }

    pub fn remaining(&self) -> usize {
        self.remaining
    }

    pub fn take_one(&mut self) -> bool {
        if self.remaining == 0 {
            return false;
        }
        self.remaining -= 1;
        true
    }

    pub fn cancel(&mut self) {
        self.remaining = 0;
    }

    /// Poll without work at zero quota. The reader owns the partial index,
    /// so the host can abandon this batch without retaining a job object.
    pub fn index_pages(&mut self, reader: &mut TextReader<'_>) -> Result<Option<usize>, EpubError> {
        let mut result = reader.try_index_more(0)?;
        while result.is_none() && self.take_one() {
            result = reader.try_index_more(1)?;
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::{Cause::*, Change, Effects, Session};

    #[test]
    fn lifecycle_accepts_each_transition_once_and_close_is_terminal() {
        let mut session = Session::default();
        assert!(core::mem::size_of::<Session>() <= 3);
        for cause in [Suspend, Resume, Close] {
            assert_eq!(session.lifecycle(cause), None);
        }
        for cause in [Open, Hidden, Suspend, Shown, Resume, Suspend, Close] {
            assert_eq!(session.lifecycle(cause), Some(cause));
            assert_eq!(session.lifecycle(cause), None);
            assert_eq!(session.visible(), matches!(cause, Open | Resume));
            if !session.accepts_input() {
                assert_eq!(session.changed(Change::Turned), Effects::default());
                assert_eq!(session.jumped(), Effects::default());
            }
        }
        for cause in [Resume, Open, Hidden, Shown, Turn, Jump, Reflow] {
            assert_eq!(session.lifecycle(cause), None);
        }
        assert!(!session.accepts_input());
    }

    #[test]
    fn waking_under_a_modal_waits_for_both_the_window_and_the_page() {
        let mut session = Session::default();
        assert_eq!(session.lifecycle(Open), Some(Open));
        assert_eq!(session.changed(Change::Opened).events[0], Some(Hidden));
        assert_eq!(session.lifecycle(Suspend), Some(Suspend));
        assert_eq!(session.lifecycle(Hidden), None);
        assert_eq!(session.changed(Change::Closed), Effects::default());
        assert_eq!(session.lifecycle(Resume), Some(Resume));
        assert!(!session.visible());
        assert_eq!(session.lifecycle(Shown), None);
        assert!(!session.visible());
        assert_eq!(session.changed(Change::Closed).events[0], Some(Shown));
        assert!(session.visible());
    }

    #[test]
    fn resized_preserves_overlay_and_skips_persistence() {
        let mut session = Session::default();
        assert_eq!(session.lifecycle(Open), Some(Open));
        assert_eq!(session.changed(Change::Opened).events[0], Some(Hidden));
        assert!(!session.visible());

        let effects = session.resized();
        assert_eq!(effects.refresh, super::Refresh::Layout);
        assert!(!effects.save_position);
        assert!(!effects.save_settings);
        assert_eq!(effects.events, [Some(Reflow), None]);
        // Overlay remains active until explicitly dismissed.
        assert!(!session.visible());

        assert_eq!(session.lifecycle(Suspend), Some(Suspend));
        assert_eq!(session.resized(), Effects::default());
        assert_eq!(session.lifecycle(Close), Some(Close));
        assert_eq!(session.resized(), Effects::default());
    }
}
