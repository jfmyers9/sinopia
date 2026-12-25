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
    let result = if suppress {
        device.discard_report().map(|()| None)
    } else {
        device.poll()
    };
    match result {
        Ok(event) => event,
        Err(error) => {
            println!("X4 touch disabled, using keys: {error}");
            *touch = None;
            None
        }
    }
}

impl Touch {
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

    /// At most one status byte, one eight-byte point and one clear. A failed
    /// transfer invalidates the contact, even if the caller continues polling.
    pub(super) fn poll(&mut self) -> io::Result<Option<Event>> {
        self.read_report()
            .inspect_err(|_| self.contact = Contact::Blocked)
    }

    /// One status read and at most one clear. Stale coordinates are irrelevant.
    fn discard_report(&mut self) -> io::Result<()> {
        let mut status = [0];
        self.bus.read(STATUS, &mut status)?;
        if status[0] & 0x80 != 0 {
            self.bus.write(&CLEAR)?;
            self.contact = if status[0] == 0x80 {
                Contact::Idle
            } else {
                Contact::Blocked
            };
        } else if !matches!(self.contact, Contact::Idle) {
            // No new data is not a release. A finger or Home press from
            // the previous screen must still lift before input resumes.
            self.contact = Contact::Blocked;
        }
        Ok(())
    }

    fn read_report(&mut self) -> io::Result<Option<Event>> {
        let mut report = [0; 10];
        self.bus.read(STATUS, &mut report[..1])?;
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
        read?;
        clear?;
        // QY DTM2 wire order already matches portrait (x, y). Contact
        // checks the raw coordinates before classifying the release.
        Ok(self.contact.report(&report, now))
    }
}
