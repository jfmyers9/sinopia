//! QY UC8179 only. FreeInk 564922d Uc8179Driver::startBwRefresh and
//! displayFinish describe the factory monochrome partial sequence. We
//! keep that path unless the separate lab build selects reader tables.
use super::{Bus, Frame, PageTurn, Panel, io};

#[cfg(test)]
mod tests;

// Conservative trial cadence, pending ghosting measurements on this glass.
const PARTIALS: u8 = 5;

#[derive(Default)]
pub(super) struct History {
    // Zero cadence is the original full-only profile. A zero counter
    // requires a clean seed even on differential-capable panels.
    remaining: u8,
    cadence: u8,
    pub(super) partial_pending: bool,
    pub(super) power_pending: bool,
}

impl History {
    pub(super) fn enabled(&self) -> bool {
        self.cadence != 0
    }
}

impl<B: Bus> Panel<B> {
    /// Explicit opt-in on the twice-probed daily panel. Even a first
    /// call to present_turn must establish a clean baseline on boot/wake.
    pub(super) fn enable_differential(&mut self) {
        self.1.remaining = 0;
        self.1.cadence = PARTIALS + 1;
    }

    #[cfg(feature = "x4-daily")]
    pub(super) fn set_refresh(&mut self, pages: u8) {
        if self.1.enabled() && self.1.cadence != pages {
            self.1.cadence = pages.clamp(1, 12);
            // Start a fresh cycle after changing the page setting.
            self.1.remaining = 0;
        }
    }

    pub(super) fn partial_turn(&self) -> bool {
        self.1.enabled() && self.1.remaining > 0
    }

    #[cfg(test)]
    pub(super) fn present_turn(&mut self, frame: &Frame) -> io::Result<()> {
        self.update(frame, true)
    }

    /// Sample the keyboard on the same task, only during long waits. Keep
    /// the actual panel history (including fault recovery) across the loan.
    pub(super) fn present_key(
        &mut self,
        frame: &Frame,
        partial: bool,
        poll: &mut dyn FnMut(),
    ) -> io::Result<()> {
        let mut panel = Panel(Polling(&mut self.0, poll), std::mem::take(&mut self.1));
        // Typing keeps its own conservative cadence even if page turns
        // are configured for full refresh or longer intervals.
        let cadence = panel.1.cadence;
        if panel.1.enabled() {
            panel.1.cadence = PARTIALS + 1;
            panel.1.remaining = panel.1.remaining.min(PARTIALS);
        }
        let result = panel.update(frame, partial);
        panel.1.cadence = cadence;
        panel.1.remaining = panel.1.remaining.min(cadence.saturating_sub(1));
        self.1 = panel.1;
        result
    }

    pub(super) fn update(&mut self, frame: &Frame, eligible: bool) -> io::Result<()> {
        self.update_inner(frame, eligible, None)
    }

    pub(super) fn reader_turn(
        &mut self,
        frame: &Frame,
        prepare: &mut dyn FnMut(),
    ) -> io::Result<()> {
        self.update_inner(frame, true, Some(PageTurn { prepare }))
    }

    fn update_inner(
        &mut self,
        frame: &Frame,
        eligible: bool,
        turn: Option<PageTurn<'_>>,
    ) -> io::Result<()> {
        if !self.1.enabled() {
            return self.draw(frame, false, turn);
        }
        let remaining = self.1.remaining;
        let partial = eligible && self.partial_turn();
        // Fail closed before the first fallible operation. DTM1 is only
        // trusted after BUSY, the full copy and power-off all succeeded.
        self.1.remaining = 0;
        self.draw(frame, partial, turn)?;
        self.1.remaining = if partial {
            remaining - 1
        } else {
            self.1.cadence - 1
        };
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

// Borrow the bus exclusively. Never poll inside SPI transfers or the short
// BUSY assertion loop. The original monotonic deadlines still apply.
struct Polling<'a, B>(&'a mut B, &'a mut dyn FnMut());

impl<B: Bus> Bus for Polling<'_, B> {
    fn reset(&mut self, high: u32, low: u32, settle: u32) -> io::Result<()> {
        self.0.reset(high, low, settle)
    }

    fn read(&mut self, command: u8, bytes: &mut [u8]) -> io::Result<()> {
        self.0.read(command, bytes)
    }

    fn write(&mut self, data: bool, bytes: &[u8]) -> io::Result<()> {
        self.0.write(data, bytes)
    }

    fn write_band(&mut self, rows: &[[u8; 100]; 8]) -> io::Result<()> {
        self.0.write_band(rows)
    }

    fn drain_bands(&mut self) -> io::Result<()> {
        self.0.drain_bands()
    }

    fn busy(&self) -> bool {
        self.0.busy()
    }

    fn delay(&mut self, ms: u32) {
        self.0.delay(ms);
        if ms >= 10 {
            (self.1)();
        }
    }

    fn now_ms(&self) -> u64 {
        self.0.now_ms()
    }
}
