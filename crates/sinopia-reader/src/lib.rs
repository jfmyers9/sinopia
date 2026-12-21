//! Portable application policy. Hosts supply I/O and timestamps and decide
//! when to run the next batch of work. Session state and quotas are
//! allocation-free. Document, frame and optional service buffers are separate.
#![no_std]

pub mod app;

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

/// A single reading surface with one modal layer. The host window can also
/// be obscured independently. The screen retains the authoritative anchor.
#[derive(Default, Debug)]
pub struct Session {
    overlay: bool,
    occluded: bool,
}

impl Session {
    pub fn visible(&self) -> bool {
        !self.overlay && !self.occluded
    }

    pub fn occluded(&self) -> bool {
        self.occluded
    }

    fn visibility(&self, was_visible: bool) -> Option<Cause> {
        match (was_visible, self.visible()) {
            (true, false) => Some(Cause::Hidden),
            (false, true) => Some(Cause::Shown),
            _ => None,
        }
    }

    pub fn set_occluded(&mut self, hidden: bool) -> Option<Cause> {
        let was_visible = self.visible();
        self.occluded = hidden;
        self.visibility(was_visible)
    }

    /// Use for reader commands. Hosts with native controls may instead feed
    /// completed transitions to changed() or jumped().
    pub fn dispatch(
        &mut self,
        screen: &mut ReaderScreen<'_>,
        command: Command,
        frame: &Frame,
    ) -> Result<(Change, Effects), EpubError> {
        let change = screen.handle(command, frame)?;
        Ok((change, self.changed(change)))
    }

    /// Supply only successful changes. No-op input and failed turns produce
    /// no writes or redraws. A reflow preserves the original source anchor.
    pub fn changed(&mut self, change: Change) -> Effects {
        let mut effects = Effects::default();
        match change {
            Change::None | Change::Exit => {}
            Change::Turned => return Self::navigation(Cause::Turn),
            Change::Redraw => effects.refresh = Refresh::Overlay,
            Change::Opened | Change::Closed | Change::Reflow => {
                let was_visible = self.visible();
                self.overlay = change == Change::Opened;
                if change == Change::Reflow {
                    effects.refresh = Refresh::Layout;
                    effects.save_settings = true;
                    effects.events[0] = Some(Cause::Reflow);
                } else {
                    effects.refresh = Refresh::Overlay;
                }
                let index = usize::from(change == Change::Reflow);
                effects.events[index] = self.visibility(was_visible);
            }
        }
        effects
    }

    /// Successful explicit navigation, distinct from a page turn or restore.
    pub fn jumped(&self) -> Effects {
        Self::navigation(Cause::Jump)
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
