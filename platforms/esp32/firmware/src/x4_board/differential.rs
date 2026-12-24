//! QY UC8179 only. FreeInk 564922d Uc8179Driver::startBwRefresh and
//! displayFinish describe the factory monochrome partial sequence. We
//! deliberately avoid reader-specific RAM tables and windowed updates.
use super::{Bus, Frame, Panel, io};

#[cfg(test)]
mod tests;

// Conservative trial cadence, pending ghosting measurements on this glass.
const TURNS: u8 = 5;

#[derive(Default)]
pub(super) struct History {
    // None is the original full-only profile. Zero requires a clean seed.
    remaining: Option<u8>,
    pub(super) partial_pending: bool,
    pub(super) power_pending: bool,
}

impl History {
    pub(super) fn enabled(&self) -> bool {
        self.remaining.is_some()
    }
}

impl<B: Bus> Panel<B> {
    /// Explicit opt-in on the twice-probed daily panel. Even a first
    /// call to present_turn must establish a clean baseline on boot/wake.
    pub(super) fn enable_differential(&mut self) {
        self.1.remaining = Some(0);
    }

    /// Only for an ordinary turn from a reading page. All other screens
    /// go through Display::present and therefore request a full refresh.
    pub(super) fn present_turn(&mut self, frame: &Frame) -> io::Result<()> {
        self.update(frame, true)
    }

    pub(super) fn update(&mut self, frame: &Frame, turn: bool) -> io::Result<()> {
        let Some(remaining) = self.1.remaining else {
            return self.draw(frame, false);
        };
        // Fail closed before the first fallible operation. DTM1 is only
        // trusted after BUSY, the full copy and power-off all succeeded.
        self.1.remaining = Some(0);
        let partial = turn && remaining > 0;
        self.draw(frame, partial)?;
        self.1.remaining = Some(if partial { remaining - 1 } else { TURNS });
        Ok(())
    }

    pub(super) fn exit_partial(&mut self) -> io::Result<()> {
        if self.1.partial_pending {
            self.0.command(0x92, &[])?;
            self.1.partial_pending = false;
        }
        Ok(())
    }

    /// A timed-out waveform may have finished since the last attempt.
    /// Close its partial mode and confirm power-off before writing RAM.
    pub(super) fn recover(&mut self) -> io::Result<()> {
        self.exit_partial()?;
        if self.1.power_pending {
            self.power(false)?;
        }
        Ok(())
    }
}
