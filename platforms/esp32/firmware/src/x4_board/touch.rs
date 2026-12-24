//! Polled X4 Pro GT911. See FreeInk 564922d, XTEINK_X4_PRO and beginGt911.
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

pub(super) struct Touch {
    bus: Hardware,
    contact: Contact,
}

/// Drain reports even when a physical button takes priority. A contact
/// begun during suspension must not turn a page on release after wake.
pub(super) fn sample(touch: &mut Option<Touch>, suppress: bool) -> Option<Event> {
    let device = touch.as_mut()?;
    match device.poll() {
        Ok(_) if suppress => {
            if !matches!(device.contact, Contact::Idle) {
                device.contact = Contact::Blocked;
            }
            None
        }
        Ok(event) => event,
        Err(error) => {
            println!("X4 touch disabled, using keys: {error}");
            *touch = None;
            None
        }
    }
}

impl Touch {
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
        let clear = self.bus.write(&[0x81, 0x4e, 0]);
        read?;
        clear?;
        if point {
            let x = u16::from_le_bytes([report[2], report[3]]);
            let y = u16::from_le_bytes([report[4], report[5]]);
            // FreeInk swapXY + flipY yields native (y, 479-x). Invert
            // Sinopia's clockwise scan (799-v, u). Reversed transmission
            // order is a controller detail, not another coordinate flip.
            let (Some(u), Some(v)) = (479u16.checked_sub(x), 799u16.checked_sub(y)) else {
                self.contact = Contact::Blocked;
                return Ok(None);
            };
            report[2..4].copy_from_slice(&u.to_le_bytes());
            report[4..6].copy_from_slice(&v.to_le_bytes());
        }
        Ok(self.contact.report(&report, now))
    }
}
