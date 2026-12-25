//! ESP-IDF 5.5.5 on ESP32-S3. UART0 is the primary console, USB
//! Serial/JTAG is its nonblocking secondary output. No pad or CDC changes.
use esp_idf_sys::{self as sys, esp};
use std::{io, marker::PhantomData};

// IDF requires installing and freeing the ISR on the same core. Keep the
// driver on the CPU0-affined app_main task, including error unwinding.
const _: () = assert!(sys::CONFIG_ESP_MAIN_TASK_AFFINITY_CPU0 == 1);
const _: () = assert!(sys::CONFIG_FREERTOS_HZ >= 100);
#[derive(Default)]
pub(super) struct Driver(PhantomData<*mut ()>);

impl Driver {
    pub(super) fn install(&mut self) -> io::Result<()> {
        let mut config = sys::usb_serial_jtag_driver_config_t {
            rx_buffer_size: super::RX as u32,
            tx_buffer_size: 512,
        };
        // SAFETY: The daily task is the sole installer. IDF rejects an
        // existing owner and copies the sizes before returning. Switch
        // console output to the same TX ring only after install succeeds.
        unsafe {
            esp!(sys::usb_serial_jtag_driver_install(&mut config)).map_err(io::Error::other)?;
            sys::esp_vfs_usb_serial_jtag_use_driver();
        }
        Ok(())
    }

    pub(super) fn read(&mut self, buffer: &mut [u8], ticks: u32) -> i32 {
        // SAFETY: Only while installed. IDF copies at most the supplied
        // slice length (at most 512) synchronously and retains no pointer.
        unsafe {
            sys::usb_serial_jtag_read_bytes(buffer.as_mut_ptr().cast(), buffer.len() as u32, ticks)
        }
    }

    pub(super) fn write(&mut self, bytes: &[u8]) -> i32 {
        // SAFETY: One bounded copy into the installed driver's ring. No
        // waiting for space and no VFS newline translation of protocol data.
        unsafe { sys::usb_serial_jtag_write_bytes(bytes.as_ptr().cast(), bytes.len(), 0) }
    }

    pub(super) fn flush(&mut self) -> io::Result<()> {
        // SAFETY: Called after a successful enqueue and before teardown.
        // Allow at most 100 ms, including on unplug or a stalled host.
        let status = unsafe { sys::usb_serial_jtag_wait_tx_done(sys::CONFIG_FREERTOS_HZ / 10) };
        if status != sys::ESP_OK {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }

    pub(super) fn uninstall(&mut self) {
        // SAFETY: Restore VFS under its locks before releasing the ISR
        // and both rings. The default console keeps its USB output.
        unsafe {
            sys::esp_vfs_usb_serial_jtag_use_nonblocking();
            sys::usb_serial_jtag_driver_uninstall();
        }
    }
}
