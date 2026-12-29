//! ESP32-S3 SPI2, X4 Pro board wiring and UC8179 clock from FreeInk
//! 564922d. Manual CS/DC, mode 0, MSB first, no MISO.
use super::{
    CLOCK, DC, SDA, SELECT,
    transfer::{BAND, FIFO, Port},
    write,
};
use esp_idf_sys::{self as sys, esp};
use std::{io, ptr};

const HOST: sys::spi_host_device_t = sys::spi_host_device_t_SPI2_HOST;
const CLOCK_HZ: i32 = 16_000_000;
const WAIT: sys::TickType_t = sys::CONFIG_FREERTOS_HZ.div_ceil(20); // 50 ms
const _: () = assert!(FIFO <= sys::SOC_SPI_MAXIMUM_BUFFER_SIZE as usize);

// The ISR must never borrow a caller's stack or framebuffer on timeout.
// The S3 FIFO loader reads whole words, even for a one-byte command.
#[repr(C)]
struct Slot {
    transaction: sys::spi_transaction_t,
    bytes: [u8; BAND],
}

const _: () = assert!(std::mem::offset_of!(Slot, bytes).is_multiple_of(4));

pub(super) struct Spi {
    device: sys::spi_device_handle_t,
    slot: *mut Slot,
    pending: bool,
    dma: bool,
}

impl Spi {
    pub(super) fn open() -> io::Result<Self> {
        // Fall back only at initialization, before writing any panel data.
        // Never retry a failed transmission on the same controller state.
        let spi = Self::configure(true).or_else(|_| Self::configure(false))?;
        println!("X4 SPI dma={}", spi.dma);
        Ok(spi)
    }

    fn configure(dma: bool) -> io::Result<Self> {
        let mut bus = sys::spi_bus_config_t {
            sclk_io_num: CLOCK,
            data4_io_num: -1,
            data5_io_num: -1,
            data6_io_num: -1,
            data7_io_num: -1,
            max_transfer_sz: if dma { BAND } else { FIFO } as i32,
            ..Default::default()
        };
        bus.__bindgen_anon_1.mosi_io_num = SDA;
        bus.__bindgen_anon_2.miso_io_num = -1;
        bus.__bindgen_anon_3.quadwp_io_num = -1;
        bus.__bindgen_anon_4.quadhd_io_num = -1;
        let config = sys::spi_device_interface_config_t {
            clock_speed_hz: CLOCK_HZ,
            mode: 0,
            spics_io_num: -1,
            flags: sys::SPI_DEVICE_HALFDUPLEX,
            queue_size: 1,
            ..Default::default()
        };
        // SAFETY: IDF consumes both configs during setup. Only create the
        // owner after bus initialization so failures never free another bus.
        unsafe {
            esp!(sys::spi_bus_initialize(
                HOST,
                &bus,
                if dma {
                    sys::spi_common_dma_t_SPI_DMA_CH_AUTO
                } else {
                    sys::spi_common_dma_t_SPI_DMA_DISABLED
                }
            ))
            .map_err(io::Error::other)?;
            let mut spi = Self {
                device: ptr::null_mut(),
                slot: ptr::null_mut(),
                pending: false,
                dma,
            };
            spi.slot = sys::heap_caps_calloc(
                1,
                size_of::<Slot>(),
                sys::MALLOC_CAP_INTERNAL | sys::MALLOC_CAP_8BIT | sys::MALLOC_CAP_DMA,
            )
            .cast();
            if spi.slot.is_null() {
                return Err(io::ErrorKind::OutOfMemory.into());
            }
            let mut device = ptr::null_mut();
            esp!(sys::spi_bus_add_device(HOST, &config, &mut device)).map_err(io::Error::other)?;
            spi.device = device;
            let mut khz = 0;
            esp!(sys::spi_device_get_actual_freq(device, &mut khz)).map_err(io::Error::other)?;
            if !(1..=CLOCK_HZ / 1000).contains(&khz) {
                return Err(io::Error::other("X4 SPI clock out of range"));
            }
            Ok(spi)
        }
    }

    pub(super) fn write(&mut self, data: bool, bytes: &[u8]) -> io::Result<()> {
        if self.pending {
            // Never reassert CS while an earlier transfer may still run.
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.write_selected(data, bytes)
    }

    fn finish(&mut self) -> io::Result<()> {
        let mut completed = ptr::null_mut();
        // SAFETY: Exactly one queued transaction. Its storage remains
        // private to IDF until the completion is collected.
        unsafe {
            esp!(sys::spi_device_get_trans_result(
                self.device,
                &mut completed,
                WAIT
            ))
            .map_err(io::Error::other)?;
            if completed != &raw mut (*self.slot).transaction {
                return Err(io::Error::other("unexpected X4 SPI completion"));
            }
        }
        self.pending = false;
        Ok(())
    }
}

impl Port for Spi {
    fn dma(&self) -> bool {
        self.dma
    }

    fn dc(&mut self, data: bool) -> io::Result<()> {
        write(DC, data)
    }

    fn cs(&mut self, high: bool) -> io::Result<()> {
        write(SELECT, high)
    }

    fn queued(&self) -> bool {
        self.pending
    }

    fn complete(&mut self) -> io::Result<()> {
        self.finish()
    }

    fn queue(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.pending {
            return Err(io::ErrorKind::TimedOut.into());
        }
        // SAFETY: Open allocated an aligned zeroed Slot. Each previous
        // chunk completed before reusing it. Only length bits go on wire.
        unsafe {
            let slot = &mut *self.slot;
            slot.bytes[..bytes.len()].copy_from_slice(bytes);
            slot.transaction.length = bytes.len() * 8;
            slot.transaction.__bindgen_anon_1.tx_buffer = slot.bytes.as_ptr().cast();
            esp!(sys::spi_device_queue_trans(
                self.device,
                &mut slot.transaction,
                WAIT
            ))
            .map_err(io::Error::other)?;
        }
        self.pending = true;
        Ok(())
    }
}

impl Drop for Spi {
    fn drop(&mut self) {
        if self.pending && self.finish().is_err() {
            // Neither free live ISR storage nor detach a busy device. Leave
            // this one slot and SPI2 claimed until reset on a hard stall.
            println!("X4 SPI still pending, retaining bus");
            return;
        }
        // SAFETY: No pending transaction. Release the slot and remove
        // any registered device before returning SPI2 to the next open.
        unsafe {
            sys::heap_caps_free(self.slot.cast());
            if !self.device.is_null() && sys::spi_bus_remove_device(self.device) != sys::ESP_OK {
                println!("X4 SPI device removal failed");
                return;
            }
            if sys::spi_bus_free(HOST) != sys::ESP_OK {
                println!("X4 SPI bus release failed");
            }
        }
    }
}
