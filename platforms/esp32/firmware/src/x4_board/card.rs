//! X4 Pro SDMMC. Only publish the mount after block I/O works with the
//! data-path gate held low. No formatting, file creation or write probes.
use std::io;

#[cfg(not(test))]
mod idf;
#[cfg(test)]
mod tests;

// FreeInk SDK 564922d, SdmmcBlockDevice::begin and X4 Pro board notes.
const ATTEMPTS: usize = 4;

trait Slot {
    fn gate_high(&mut self, high: bool) -> io::Result<()>;
    fn delay(&mut self, ms: u64);
    fn mount_fat(&mut self) -> io::Result<()>;
    fn read_sector_zero(&mut self) -> io::Result<()>;
    fn unmount(&mut self) -> io::Result<()>;
}

struct Mounted<S: Slot>(S);

impl<S: Slot> Mounted<S> {
    fn mount(mut slot: S) -> io::Result<Self> {
        for attempt in 1..=ATTEMPTS {
            // GPIO5 gates the data path throughout the session. A retry
            // must include the entire FAT mount, not only card detection.
            slot.gate_high(true)?;
            slot.delay(80);
            if let Err(error) = slot.gate_high(false) {
                slot.gate_high(true)?;
                return Err(error);
            }
            slot.delay(120);
            let error = match slot.mount_fat() {
                Err(error) => error,
                Ok(()) => match slot.read_sector_zero() {
                    Ok(()) => return Ok(Self(slot)),
                    Err(error) => {
                        // Never cycle a gate under a possibly live filesystem.
                        slot.unmount()?;
                        error
                    }
                },
            };
            if attempt == ATTEMPTS || error.kind() == io::ErrorKind::OutOfMemory {
                slot.gate_high(true)?;
                return Err(error);
            }
        }
        unreachable!("at least one SD attempt")
    }
}

impl<S: Slot> Drop for Mounted<S> {
    fn drop(&mut self) {
        if let Err(error) = self.0.unmount().and_then(|()| self.0.gate_high(true)) {
            println!("X4 SD cleanup failed: {error}");
        }
    }
}

#[cfg(not(test))]
pub(super) struct Card {
    _mount: Mounted<idf::Port>,
}

#[cfg(not(test))]
impl Card {
    pub(super) fn mount() -> io::Result<Self> {
        Ok(Self {
            _mount: Mounted::mount(idf::Port::open()?)?,
        })
    }

    pub(super) fn root(&self) -> &std::path::Path {
        std::path::Path::new(idf::ROOT.to_str().expect("ASCII mount point"))
    }
}
