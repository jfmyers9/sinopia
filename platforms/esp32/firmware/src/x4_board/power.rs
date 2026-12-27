//! X4 Pro only. FreeInk SDK 564922d, FrontlightManager and PowerManager.
use std::io;

#[cfg(not(test))]
mod idf;
#[cfg(not(test))]
use idf::{Pwm, Wake};
#[cfg(not(test))]
pub(crate) use idf::{boot_cause, start_board};
#[cfg(test)]
mod tests;
#[cfg(test)]
use tests::{Pwm, Wake};

// X4 Pro RTC-capable output pads. Keep the battery latch asserted
// while the active-low touch and card supplies are off. Panel RESET is
// not the hardware Reset button. Keep it inactive until the next probe.
const LATCH: i32 = 1;
const POWER: i32 = 3;
const SLEEP_HIGH: [i32; 4] = [LATCH, 2, 5, 14];

fn power_wake(deep_reset: bool, ext1: bool, mask: u64) -> bool {
    deep_reset && ext1 && mask == 1 << POWER
}

const MAX: u32 = (1 << 10) - 1;

fn duties(brightness: u8, warmth: u8) -> io::Result<[u32; 2]> {
    if brightness > 100 || warmth > 100 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if brightness == 0 {
        return Ok([0, 0]);
    }
    // FreeInk's perceptual curve. Split *after* scaling, so even 1% at
    // mid warmth lights one channel and the sum never exceeds 10 bits.
    let level = (f32::from(brightness) / 100.0).powf(1.6554);
    let total = ((level * MAX as f32).round() as u32).clamp(1, MAX);
    let warm = (total * u32::from(warmth) + 50) / 100;
    Ok([total - warm, warm])
}

pub(super) struct Light {
    pwm: Pwm,
    current: Option<[u32; 2]>,
}

impl Light {
    pub(super) fn open() -> io::Result<Self> {
        Self::start(Pwm::claim()?)
    }

    fn start(pwm: Pwm) -> io::Result<Self> {
        // Install cleanup before configuring even the first channel.
        let mut light = Self {
            pwm,
            current: Some([0; 2]),
        };
        light.pwm.start()?;
        Ok(light)
    }

    pub(super) fn set(&mut self, brightness: u8, warmth: u8) -> io::Result<()> {
        let next = duties(brightness, warmth)?;
        let old = self.current.ok_or(io::ErrorKind::NotConnected)?;
        // Always lower the outgoing channel first. A failed update must
        // leave neither a partially applied mix nor a stale duty cache.
        let order = if next[1] < old[1] { [1, 0] } else { [0, 1] };
        for i in order {
            if next[i] != old[i]
                && let Err(error) = self.pwm.write(i, next[i])
            {
                self.off();
                return Err(error);
            }
        }
        self.current = Some(next);
        Ok(())
    }

    fn off(&mut self) {
        if self.current.take().is_some() {
            self.pwm.stop();
        }
    }
}

impl Drop for Light {
    fn drop(&mut self) {
        self.off();
    }
}

/// Call after dropping the session, card, touch and light. A successful
/// deep sleep wakes at boot. Any return from the IDF is a failed entry.
pub(super) fn deep_sleep() -> io::Result<()> {
    let _exclusive = Pwm::claim()?;
    sleep(&mut Wake::default())
}

fn sleep(wake: &mut Wake) -> io::Result<()> {
    if !wake.released() {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    // Called only after SD unmount, touch teardown and the final paint.
    // A failed hold must not leave us asleep on an unpowered board.
    for pin in SLEEP_HIGH {
        wake.hold_high(pin)?;
    }
    wake.arm()?;
    wake.settle();
    let result = if wake.released() {
        wake.enter()
    } else {
        Err(io::ErrorKind::WouldBlock.into())
    };
    wake.disarm()?;
    result
}
