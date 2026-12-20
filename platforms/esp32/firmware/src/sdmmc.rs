//! Waveshare ESP32-S3-ePaper-3.97 native SDMMC slot. No formatting or SPI sharing.
use esp_idf_sys::{self as sys, EspError, esp};
use std::{ffi::CStr, path::Path, ptr};

const MOUNT: &CStr = c"/sdcard";

pub struct Card(*mut sys::sdmmc_card_t);

impl Card {
    pub fn mount() -> Result<Self, EspError> {
        // ESP-IDF 5.5's SDMMC_HOST_DEFAULT is a C initializer. Its BIT()
        // flags aren't emitted by bindgen. Use slot 1 at the default 20 MHz.
        const ONE_BIT: u32 = 1;
        const FOUR_BIT: u32 = 1 << 1;
        const DEINIT_ARG: u32 = 1 << 5;
        let host = sys::sdmmc_host_t {
            flags: ONE_BIT | FOUR_BIT | DEINIT_ARG,
            slot: sys::SDMMC_HOST_SLOT_1 as i32,
            max_freq_khz: sys::SDMMC_FREQ_DEFAULT as i32,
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
            unaligned_multi_block_rw_max_chunk_size: 16,
            check_buffer_alignment: Some(sys::sdmmc_host_check_buffer_alignment),
            is_slot_set_to_uhs1: Some(sys::sdmmc_host_is_slot_set_to_uhs1),
            ..Default::default()
        };
        let slot = sys::sdmmc_slot_config_t {
            clk: 16,
            cmd: 17,
            d0: 15,
            d1: 7,
            d2: 8,
            d3: 18,
            d4: -1,
            d5: -1,
            d6: -1,
            d7: -1,
            __bindgen_anon_1: sys::sdmmc_slot_config_t__bindgen_ty_1 { cd: -1 },
            __bindgen_anon_2: sys::sdmmc_slot_config_t__bindgen_ty_2 { wp: -1 },
            width: 4,
            flags: 0,
        };
        let config = sys::esp_vfs_fat_mount_config_t {
            format_if_mount_failed: false,
            max_files: 5,
            ..Default::default()
        };
        let mut card = ptr::null_mut();
        // SAFETY: IDF consumes these configs synchronously and returns an
        // owned card handle only on success. The mount path is static.
        unsafe {
            esp!(sys::esp_vfs_fat_sdmmc_mount(
                MOUNT.as_ptr(),
                &host,
                ptr::from_ref(&slot).cast(),
                &config,
                &mut card
            ))?;
        }
        Ok(Self(card))
    }

    pub fn root(&self) -> &Path {
        Path::new(MOUNT.to_str().unwrap())
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        // SAFETY: The reader and its file handles are dropped before the
        // mount guard. This is the sole owner of the successful mount.
        unsafe {
            if let Err(error) = esp!(sys::esp_vfs_fat_sdcard_unmount(MOUNT.as_ptr(), self.0)) {
                println!("SD unmount failed {error}");
            }
        }
    }
}
