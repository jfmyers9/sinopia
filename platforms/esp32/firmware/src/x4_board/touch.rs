//! Polled X4 Pro GT911 and optional read-only CW2017 on the same bus.
//! See FreeInk 564922d, XTEINK_X4_PRO, beginGt911 and BatteryMonitor.
//! No interrupt handler, config upload, event queue or shared-bus scan.
use sinopia_esp32::x4::{Event, input::Contact};
use std::io;

#[cfg(not(test))]
mod idf;
#[cfg(not(test))]
use idf::Hardware;
#[cfg(test)]
mod tests;
#[cfg(test)]
use tests::Mock as Hardware;

const PRODUCT: u16 = 0x8140;
const STATUS: u16 = 0x814e;
const POINT: u16 = 0x8150;
const CLEAR: [u8; 3] = [0x81, 0x4e, 0];

pub(super) struct Touch {
    bus: Hardware,
    contact: Contact,
    pub(super) selecting: bool,
    failures: u8,
    retry_at: u64,
    // Never perform I/O inside the polling or keyboard refresh loops.
    // Coalesce repeated faults until the main task drains both edges.
    #[cfg(feature = "x4-daily")]
    retry_started: bool,
    #[cfg(feature = "x4-daily")]
    recovered: u8,
}

/// Call once after a synchronous presentation, including boot and wake.
/// Discard just the pending report. Polling until quiet could consume the
/// first deliberate touch on the new screen.
#[cfg(any(test, feature = "x4-daily"))]
pub(super) fn after_refresh(touch: &mut Option<Touch>) {
    let _ = sample(touch, true);
}

/// Drain reports even when a physical button takes priority. A contact
/// begun during suspension must not turn a page on release after wake.
pub(super) fn sample(touch: &mut Option<Touch>, suppress: bool) -> Option<Event> {
    let device = touch.as_mut()?;
    // Keep the shared bus (including the gauge and clock) alive. Never
    // sleep in the input loop or reset the controller during a transfer.
    let recovering = device.failures != 0;
    let result = if recovering {
        if device.bus.now_ms() < device.retry_at {
            return None;
        }
        device.recover().map(|()| None)
    } else if suppress {
        device.discard_report().map(|()| None)
    } else {
        device.poll()
    };
    match result {
        Ok(event) => {
            if recovering {
                println!("X4 touch recovered after {} failures", device.failures);
                #[cfg(feature = "x4-daily")]
                {
                    device.recovered = device.failures;
                }
                device.failures = 0;
            }
            event
        }
        Err(error) => {
            // Only the first error is logged. A persistently disconnected
            // controller eventually costs one ID read every two seconds.
            if !recovering {
                #[cfg(feature = "x4-daily")]
                {
                    device.retry_started = true;
                }
                println!("X4 touch retry, using keys: {error}");
            }
            let delay_ms = (20_u64 << device.failures.min(7)).min(2000);
            device.retry_at = device.bus.now_ms().saturating_add(delay_ms);
            device.failures = device.failures.saturating_add(1);
            None
        }
    }
}

impl Touch {
    #[cfg(feature = "x4-daily")]
    pub(super) fn take_retry(&mut self) -> (bool, u8) {
        (
            std::mem::take(&mut self.retry_started),
            std::mem::take(&mut self.recovered),
        )
    }

    #[cfg(all(feature = "x4-connected", not(test)))]
    pub(super) fn calendar(&mut self) -> &mut impl super::clock::Calendar {
        &mut self.bus
    }

    /// Sample on panel open. A gauge without a loaded profile can report a
    /// spurious 0%. Require its loaded flag and a running chip, without ever
    /// uploading BATINFO, waking the gauge or changing the current contact.
    #[cfg(feature = "x4-daily")]
    pub(super) fn battery(&mut self) -> Option<(u8, bool)> {
        const VERSION: u8 = 0x00;
        const MODE: u8 = 0x08;
        const SOC_ALERT: u8 = 0x0b;
        const PROFILE_LOADED: u8 = 0x80;
        const SOC: u8 = 0x04;

        if !matches!(self.bus.gauge_read(VERSION).ok()?, 0x0d | 0x0f)
            || self.bus.gauge_read(MODE).ok()? != 0
            || self.bus.gauge_read(SOC_ALERT).ok()? & PROFILE_LOADED == 0
        {
            return None;
        }
        let percent = self.bus.gauge_read(SOC).ok()?;
        if percent > 100 {
            return None;
        }
        // GPIO21 is active-high charger STAT, input without pulls.
        match self.bus.input_level(21).ok()? {
            0 => Some((percent, false)),
            1 => Some((percent, true)),
            _ => None,
        }
    }

    pub(super) fn open() -> io::Result<Self> {
        Self::identify(Hardware::open()?)
    }

    fn identify(mut bus: Hardware) -> io::Result<Self> {
        // INT at reset selects the address. Only poll a verified GT911,
        // even if another peripheral answers on the shared I2C bus.
        for alternate in [false, true] {
            bus.reset(alternate)?;
            for address in [0x5d, 0x14] {
                bus.attach(address)?;
                let mut id = [0; 3];
                if bus.read(PRODUCT, &mut id).is_ok() && &id == b"911" {
                    return Ok(Self {
                        bus,
                        contact: Contact::Idle,
                        selecting: false,
                        failures: 0,
                        #[cfg(feature = "x4-daily")]
                        retry_started: false,
                        #[cfg(feature = "x4-daily")]
                        recovered: 0,
                        retry_at: 0,
                    });
                }
                bus.detach()?;
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "X4 GT911 unavailable",
        ))
    }

    fn recover(&mut self) -> io::Result<()> {
        // Never acknowledge a register on an unidentified peripheral.
        let mut id = [0; 3];
        self.bus.read(PRODUCT, &mut id)?;
        if &id != b"911" {
            return Err(io::ErrorKind::NotFound.into());
        }
        self.discard_report()
    }

    fn status(&mut self) -> io::Result<u8> {
        let mut status = [0];
        self.bus.read(STATUS, &mut status).inspect_err(|_| {
            // An idle timeout followed by a quiet recovery should not
            // swallow the first tap. An existing contact must still lift.
            if !matches!(self.contact, Contact::Idle) {
                self.contact = Contact::Blocked;
            }
        })?;
        Ok(status[0])
    }

    /// One status read and at most one clear. Stale coordinates are irrelevant.
    fn discard_report(&mut self) -> io::Result<()> {
        let status = self.status()?;
        if status & 0x80 != 0 {
            self.contact = Contact::Blocked;
            self.bus.write(&CLEAR)?;
            if status == 0x80 {
                self.contact = Contact::Idle;
            }
        } else if !matches!(self.contact, Contact::Idle) {
            // No new data is not a release. A finger or Home press from
            // the previous screen must still lift before input resumes.
            self.contact = Contact::Blocked;
        }
        Ok(())
    }

    #[cfg(all(feature = "x4-daily", not(test)))]
    pub(super) fn tracking(&self) -> bool {
        matches!(
            self.contact,
            Contact::Tracking { .. } | Contact::Home { .. }
        )
    }

    /// At most one status byte, one eight-byte point and one clear.
    pub(super) fn poll(&mut self) -> io::Result<Option<Event>> {
        let mut report = [0; 10];
        report[0] = self.status()?;
        if report[0] & 0x80 == 0 {
            return Ok(None);
        }
        let now = self.bus.now_ms();
        // This variant starts at X-low, without a tracking ID. Use ID 0
        // only for a single contact. Never trust the nibble as a byte count.
        let point = report[0] == 0x81;
        let read = if point {
            self.bus.read(POINT, &mut report[2..])
        } else {
            Ok(())
        };
        // Clear even a damaged point. Do not deliver any gesture, including
        // release or Home, until the controller acknowledges the clear.
        let clear = self.bus.write(&CLEAR);
        read.and(clear)
            .inspect_err(|_| self.contact = Contact::Blocked)?;
        // QY DTM2 wire order already matches portrait (x, y). Contact
        // checks the raw coordinates before classifying the release.
        Ok(self.contact.report_mode(&report, now, self.selecting))
    }
}
