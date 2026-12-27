//! X4 Pro only. ESP-IDF 5.5.5 owns slot initialization and FAT registration.
use super::Slot;
use esp_idf_sys::{self as sys, esp};
use std::{
    ffi::CStr,
    io,
    ptr::{self, NonNull},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

pub(super) const ROOT: &CStr = c"/sdcard";
#[cfg(feature = "x4-daily")]
pub(in crate::x4_board) fn capacity() -> Option<(u64, u64)> {
    let (mut total, mut free) = (0, 0);
    // SAFETY: ROOT is static and both output pointers are writable for
    // this call. An absent or removed card must report unavailable.
    let rc = unsafe { sys::esp_vfs_fat_info(ROOT.as_ptr(), &mut total, &mut free) };
    (rc == 0 && free <= total && total != 0).then_some((total, free))
}

const ENABLE_N: i32 = 5;
const CLK: i32 = 41;
const CMD: i32 = 42;
const DAT0: i32 = 40;
const SECTOR: usize = 512;

// Reject a second owner *before* pulsing the gate under a live mount.
static CLAIMED: AtomicBool = AtomicBool::new(false);

pub(super) struct Port {
    card: Option<NonNull<sys::sdmmc_card_t>>,
}

impl Port {
    pub(super) fn open() -> io::Result<Self> {
        if CLAIMED.swap(true, Ordering::AcqRel) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let port = Self { card: None };
        let config = sys::gpio_config_t {
            pin_bit_mask: 1 << ENABLE_N,
            mode: sys::gpio_mode_t_GPIO_MODE_OUTPUT,
            ..Default::default()
        };
        // SAFETY: Exclusive ownership of the X4 SD pads. Clear retained
        // holds and preload the inactive level before enabling the output.
        unsafe {
            for pad in [CLK, CMD, DAT0] {
                esp!(sys::gpio_hold_dis(pad)).map_err(io::Error::other)?;
            }
            esp!(sys::gpio_set_level(ENABLE_N, 1)).map_err(io::Error::other)?;
            esp!(sys::gpio_config(&config)).map_err(io::Error::other)?;
            esp!(sys::gpio_hold_dis(ENABLE_N)).map_err(io::Error::other)?;
        }
        Ok(port)
    }

    fn handle(&self) -> io::Result<NonNull<sys::sdmmc_card_t>> {
        self.card.ok_or(io::ErrorKind::NotConnected.into())
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        // If unmount failed IDF may already have consumed the handle.
        // Do not unmount twice or let another mount change the gate.
        if self.card.is_none() {
            CLAIMED.store(false, Ordering::Release);
        }
    }
}

impl Slot for Port {
    fn gate_high(&mut self, high: bool) -> io::Result<()> {
        // SAFETY: GPIO5 remains our output until the mount guard is dropped.
        unsafe { esp!(sys::gpio_set_level(ENABLE_N, high.into())) }.map_err(io::Error::other)
    }

    fn delay(&mut self, ms: u64) {
        thread::sleep(Duration::from_millis(ms));
    }

    fn mount_fat(&mut self) -> io::Result<()> {
        // SDMMC_HOST_DEFAULT capability bits (C BIT macros are omitted
        // by bindgen). IDF narrows the host to the actual one-bit slot.
        const HOST_FLAGS: u32 = 0x37; // 1/4/8-bit, DDR, deinit(slot)
        const INTERNAL_PULLUP: u32 = 1;
        let host = sys::sdmmc_host_t {
            flags: HOST_FLAGS,
            slot: sys::SDMMC_HOST_SLOT_1 as i32,
            max_freq_khz: sys::SDMMC_FREQ_HIGHSPEED as i32,
            io_voltage: 3.3,
            init: Some(sys::sdmmc_host_init),
            set_bus_width: Some(sys::sdmmc_host_set_bus_width),
            get_bus_width: Some(sys::sdmmc_host_get_slot_width),
            set_bus_ddr_mode: Some(sys::sdmmc_host_set_bus_ddr_mode),
            set_card_clk: Some(sys::sdmmc_host_set_card_clk),
            set_cclk_always_on: Some(sys::sdmmc_host_set_cclk_always_on),
            do_transaction: Some(sys::sdmmc_host_do_transaction),
            __bindgen_anon_1: sys::sdmmc_host_t__bindgen_ty_1 {
                deinit_p: Some(sys::sdmmc_host_deinit_slot),
            },
            io_int_enable: Some(sys::sdmmc_host_io_int_enable),
            io_int_wait: Some(sys::sdmmc_host_io_int_wait),
            get_real_freq: Some(sys::sdmmc_host_get_real_freq),
            set_input_delay: Some(sys::sdmmc_host_set_input_delay),
            unaligned_multi_block_rw_max_chunk_size: 8,
            check_buffer_alignment: Some(sys::sdmmc_host_check_buffer_alignment),
            is_slot_set_to_uhs1: Some(sys::sdmmc_host_is_slot_set_to_uhs1),
            ..Default::default()
        };
        let slot = sys::sdmmc_slot_config_t {
            clk: CLK,
            cmd: CMD,
            d0: DAT0,
            d1: -1,
            d2: -1,
            d3: -1,
            d4: -1,
            d5: -1,
            d6: -1,
            d7: -1,
            __bindgen_anon_1: sys::sdmmc_slot_config_t__bindgen_ty_1 { cd: -1 },
            __bindgen_anon_2: sys::sdmmc_slot_config_t__bindgen_ty_2 { wp: -1 },
            width: 1,
            flags: INTERNAL_PULLUP,
        };
        let config = sys::esp_vfs_fat_mount_config_t {
            format_if_mount_failed: false,
            max_files: 5,
            ..Default::default()
        };
        let mut card = ptr::null_mut();
        // SAFETY: IDF consumes the configs synchronously, handles failed
        // mounts internally and returns an owned card only on success.
        let status = unsafe {
            sys::esp_vfs_fat_sdmmc_mount(
                ROOT.as_ptr(),
                &host,
                ptr::from_ref(&slot).cast(),
                &config,
                &mut card,
            )
        };
        if status == sys::ESP_ERR_NO_MEM {
            return Err(io::ErrorKind::OutOfMemory.into());
        }
        esp!(status).map_err(io::Error::other)?;
        self.card = Some(NonNull::new(card).ok_or(io::ErrorKind::InvalidData)?);
        Ok(())
    }

    fn read_sector_zero(&mut self) -> io::Result<()> {
        let card = self.handle()?.as_ptr();
        // SAFETY: This is the owned live card. Check its sector size before
        // lending IDF a single fixed-size internal DMA buffer. Nothing
        // retains the buffer after the synchronous read, even on error.
        unsafe {
            if (*card).csd.sector_size != SECTOR as i32 || (*card).csd.capacity <= 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let caps = sys::MALLOC_CAP_DMA | sys::MALLOC_CAP_INTERNAL | sys::MALLOC_CAP_8BIT;
            let buffer = NonNull::new(sys::heap_caps_malloc(SECTOR, caps))
                .ok_or(io::ErrorKind::OutOfMemory)?;
            let status = sys::sdmmc_read_sectors(card, buffer.as_ptr(), 0, 1);
            sys::heap_caps_free(buffer.as_ptr());
            esp!(status).map_err(io::Error::other)
        }
    }

    fn unmount(&mut self) -> io::Result<()> {
        let card = self.handle()?.as_ptr();
        // SAFETY: Sole owner. The reader borrows Card::root and has
        // released its handles before this guard is dropped.
        unsafe { esp!(sys::esp_vfs_fat_sdcard_unmount(ROOT.as_ptr(), card)) }
            .map_err(io::Error::other)?;
        self.card = None;
        Ok(())
    }
}
