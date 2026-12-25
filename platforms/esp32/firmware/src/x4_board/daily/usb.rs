//! The daily task exclusively owns the driver between open and close.
//! No stdin reader, polling task, or subscription outside the transfer.
use sinopia_esp32::x4::daily::UsbSerial;
use std::io::{self, ErrorKind};

#[cfg(not(test))]
#[allow(unsafe_code)]
mod idf;
#[cfg(not(test))]
use idf::Driver;
#[cfg(test)]
mod tests;
#[cfg(test)]
use tests::Driver;

const READ: usize = 512;
const RX: usize = 2048; // A complete 1,100-byte line plus headroom.
const REPLY: usize = 64; // Every v1 reply fits one USB packet.

#[derive(Default)]
pub(super) struct Serial {
    driver: Driver,
    armed: bool,
    first: Option<io::Result<u8>>,
    burst: u8,
}

impl Serial {
    fn receive(&mut self, buf: &mut [u8], ticks: u32) -> io::Result<usize> {
        let n = self.driver.read(buf, ticks);
        if n < 0 || n as usize > buf.len() {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(n as usize)
    }

    // Instead of sleeping for a whole button interval per ACK, let the
    // RX interrupt wake the daily loop. Only this wait can block on RX,
    // for at most one RTOS tick. Keep read() itself nonblocking.
    pub(super) fn wait(&mut self, active: bool) -> bool {
        if !active || !self.armed {
            return false;
        }
        // Even continuous unsolicited data must give the idle task time.
        if self.burst == 64 {
            self.burst = 0;
            return false;
        }
        self.burst += 1;
        if self.first.is_none() {
            let mut byte = [0];
            self.first = match self.receive(&mut byte, 1) {
                Ok(0) => None,
                Ok(_) => Some(Ok(byte[0])),
                Err(err) => Some(Err(err)),
            };
        }
        true
    }
}

impl UsbSerial for Serial {
    fn open(&mut self) -> io::Result<()> {
        if self.armed {
            return Err(ErrorKind::AlreadyExists.into());
        }
        self.driver.install()?;
        self.armed = true;
        // IDF services old endpoint data when it enables RX. Discard it
        // before handing bytes to the parser. Fail closed on a noisy port.
        let mut stale = [0; READ];
        for _ in 0..RX / READ + 2 {
            match self.receive(&mut stale, 0) {
                Ok(0) => return Ok(()),
                Ok(_) => {}
                Err(err) => {
                    self.close();
                    return Err(err);
                }
            }
        }
        self.close();
        Err(ErrorKind::WouldBlock.into())
    }

    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if !self.armed {
            return Err(ErrorKind::NotConnected.into());
        }
        let size = buffer.len().min(READ);
        if size == 0 {
            return Ok(0);
        }
        let mut n = 0;
        if let Some(first) = self.first.take() {
            buffer[0] = first?;
            n = 1;
        }
        if n < size {
            n += self.receive(&mut buffer[n..size], 0)?;
        }
        Ok(n)
    }

    fn send(&mut self, reply: &[u8]) -> io::Result<()> {
        if !self.armed {
            return Err(ErrorKind::NotConnected.into());
        }
        if reply.is_empty() || reply.len() > REPLY {
            return Err(ErrorKind::InvalidInput.into());
        }
        // Never retry an ambiguous prefix. Complete the terminal reply
        // before close can destroy the driver's TX ring.
        if self.driver.write(reply) != reply.len() as i32 {
            return Err(ErrorKind::WriteZero.into());
        }
        self.driver.flush()
    }

    fn close(&mut self) {
        self.first = None;
        self.burst = 0;
        if core::mem::take(&mut self.armed) {
            self.driver.uninstall();
        }
    }
}

impl Drop for Serial {
    fn drop(&mut self) {
        self.close();
    }
}
