//! X4 Pro only. Always identify over GPIO with bidirectional SDA. The
//! daily reader switches to write-only SPI2 after panel confirmation.
use super::Bus;
use esp_idf_sys::{self as sys, esp};
use std::{io, thread, time::Duration};

#[cfg(feature = "x4-daily")]
mod spi;
#[cfg(feature = "x4-daily")]
mod transfer;

const SELECT: i32 = 13;
const CLOCK: i32 = 12;
const SDA: i32 = 11;
const DC: i32 = 18;
const RESET: i32 = 14;
const BUSY_N: i32 = 6;
#[cfg(not(feature = "x4-inspect"))]
const LEFT: i32 = 0;
#[cfg(not(feature = "x4-inspect"))]
const RIGHT: i32 = 7;
#[cfg(feature = "x4-offline")]
const POWER: i32 = 3;

fn configure(mask: u64, output: bool, pull_up: bool) -> io::Result<()> {
    let config = sys::gpio_config_t {
        pin_bit_mask: mask,
        mode: if output {
            sys::gpio_mode_t_GPIO_MODE_OUTPUT
        } else {
            sys::gpio_mode_t_GPIO_MODE_INPUT
        },
        pull_up_en: if pull_up {
            sys::gpio_pullup_t_GPIO_PULLUP_ENABLE
        } else {
            sys::gpio_pullup_t_GPIO_PULLUP_DISABLE
        },
        ..Default::default()
    };
    // SAFETY: IDF consumes config synchronously. Only the X4 display and
    // button contacts appear in these masks. GPIO0 and GPIO3 remain inputs.
    unsafe { esp!(sys::gpio_config(&config)) }.map_err(io::Error::other)
}

fn write(pin: i32, high: bool) -> io::Result<()> {
    // SAFETY: Valid output-capable GPIO. Also used to preload the output
    // latch before enabling its driver (in particular active-low CS).
    unsafe { esp!(sys::gpio_set_level(pin, high.into())) }.map_err(io::Error::other)
}

fn high(pin: i32) -> bool {
    // SAFETY: Caller supplies a configured input.
    unsafe { sys::gpio_get_level(pin) != 0 }
}

fn tick() {
    // SAFETY: The ROM delay takes a fixed microsecond count, no pointers.
    unsafe { sys::esp_rom_delay_us(1) }
}

pub(super) struct Pins {
    rows: u8,
    #[cfg(feature = "x4-daily")]
    spi: Option<spi::Spi>,
}

impl Pins {
    pub(super) fn open() -> io::Result<Self> {
        write(SELECT, true)?;
        configure(1 << SELECT, true, false)?;
        let pins = Self {
            rows: 0,
            #[cfg(feature = "x4-daily")]
            spi: None,
        };
        write(RESET, true)?;
        write(CLOCK, false)?;
        write(DC, false)?;
        configure(
            (1 << CLOCK) | (1 << DC) | (1 << RESET) | (1 << SDA),
            true,
            false,
        )?;
        // SAFETY: Release only the display reset latch retained across sleep.
        unsafe { esp!(sys::gpio_hold_dis(RESET)) }.map_err(io::Error::other)?;
        configure(1 << BUSY_N, false, false)?;
        Ok(pins)
    }

    /// Called only after Panel::open has verified both probes and
    /// initialized the panel. Keep CS inactive across the pin mux change.
    #[cfg(feature = "x4-daily")]
    pub(super) fn enable_spi(&mut self) -> io::Result<()> {
        if self.spi.is_none() {
            write(SELECT, true)?;
            self.spi = Some(spi::Spi::open()?);
        }
        Ok(())
    }

    #[cfg(not(feature = "x4-inspect"))]
    pub(super) fn enable_keys(&self) -> io::Result<()> {
        #[cfg(feature = "x4-daily")]
        // SAFETY: Reclaim only our active-low EXT1 key after deep sleep.
        unsafe {
            esp!(sys::gpio_hold_dis(POWER)).map_err(io::Error::other)?;
            esp!(sys::rtc_gpio_deinit(POWER)).map_err(io::Error::other)?;
        }
        #[cfg(feature = "x4-offline")]
        configure(1 << POWER, false, true)?;
        configure((1 << LEFT) | (1 << RIGHT), false, true)
    }

    // The polling task reads only the configured GPIO levels. Its lifetime
    // is bounded by the daily reader, before wake pins are reconfigured.
    #[cfg(feature = "x4-daily")]
    pub(super) fn daily_levels() -> (bool, bool, bool) {
        (high(LEFT), high(RIGHT), high(POWER))
    }

    #[cfg(not(any(feature = "x4-inspect", feature = "x4-daily")))]
    pub(super) fn levels(&self) -> (bool, bool) {
        (high(LEFT), high(RIGHT))
    }

    #[cfg(all(feature = "x4-offline", not(feature = "x4-daily")))]
    pub(super) fn power_high(&self) -> bool {
        high(POWER)
    }

    fn send(&self, byte: u8) -> io::Result<()> {
        for bit in (0..8).rev() {
            write(SDA, byte & (1 << bit) != 0)?;
            tick();
            write(CLOCK, true)?;
            tick();
            write(CLOCK, false)?;
        }
        Ok(())
    }

    fn transfer(&self, data: bool, bytes: &[u8], response: &mut [u8]) -> io::Result<()> {
        write(DC, data)?;
        write(SELECT, false)?;
        let result: io::Result<()> = (|| {
            tick();
            for &byte in bytes {
                self.send(byte)?;
            }
            if !response.is_empty() {
                write(DC, true)?;
                configure(1 << SDA, false, true)?;
                for byte in response.iter_mut() {
                    let mut value = 0;
                    for _ in 0..8 {
                        tick();
                        value = (value << 1) | u8::from(high(SDA));
                        write(CLOCK, true)?;
                        tick();
                        write(CLOCK, false)?;
                    }
                    *byte = value;
                }
            }
            Ok(())
        })();
        let deselect = write(SELECT, true);
        result?;
        deselect?;
        if !response.is_empty() {
            configure(1 << SDA, true, false)?;
        }
        Ok(())
    }
}

impl Bus for Pins {
    fn reset(&mut self, high_ms: u32, low_ms: u32, settle_ms: u32) -> io::Result<()> {
        for (high, ms) in [(true, high_ms), (false, low_ms), (true, settle_ms)] {
            write(RESET, high)?;
            self.delay(ms);
        }
        Ok(())
    }

    fn read(&mut self, command: u8, bytes: &mut [u8]) -> io::Result<()> {
        #[cfg(feature = "x4-daily")]
        if self.spi.is_some() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        self.transfer(false, &[command], bytes)
    }

    fn write(&mut self, data: bool, bytes: &[u8]) -> io::Result<()> {
        #[cfg(feature = "x4-daily")]
        if let Some(spi) = &mut self.spi {
            return spi.write(data, bytes);
        }
        self.transfer(data, bytes, &mut [])?;
        if bytes.len() == 100 {
            self.rows += 1;
            if self.rows == 32 {
                self.rows = 0;
                self.delay(10); // yield between bursts while the panel is idle
            }
        }
        Ok(())
    }

    fn write_band(&mut self, rows: &[[u8; 100]; 8]) -> io::Result<()> {
        #[cfg(feature = "x4-daily")]
        if let Some(spi) = &mut self.spi {
            use transfer::Port;
            return spi.band(rows);
        }
        for row in rows {
            self.write(true, row)?;
        }
        Ok(())
    }

    fn drain_bands(&mut self) -> io::Result<()> {
        #[cfg(feature = "x4-daily")]
        if let Some(spi) = &mut self.spi {
            use transfer::Port;
            return spi.drain_band();
        }
        Ok(())
    }

    fn busy(&self) -> bool {
        !high(BUSY_N)
    }

    fn delay(&mut self, ms: u32) {
        if ms < 10 {
            // SAFETY: Sub-tick delays for probe pulses and refresh assertion.
            unsafe { sys::esp_rom_delay_us(ms * 1000) }
        } else {
            thread::sleep(Duration::from_millis(ms.into()));
        }
    }

    fn now_ms(&self) -> u64 {
        // SAFETY: The ESP monotonic timer is available after app_main.
        unsafe { sys::esp_timer_get_time() as u64 / 1000 }
    }
}

impl Drop for Pins {
    fn drop(&mut self) {
        let _ = write(SELECT, true);
        #[cfg(feature = "x4-daily")]
        drop(self.spi.take());
        let _ = configure(1 << SELECT, false, true);
        let _ = configure(
            (1 << CLOCK) | (1 << SDA) | (1 << DC) | (1 << RESET),
            false,
            false,
        );
    }
}
