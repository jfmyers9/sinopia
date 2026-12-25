//! Exclusive I2C0 owner in the opt-in X4 touch build. GPIO1 is a shared
//! peripheral latch and must stay high even if touch is unavailable.
use esp_idf_sys::{self as sys, esp};
use std::{io, ptr, thread, time::Duration};

#[cfg(not(feature = "x4-daily"))]
const LATCH: i32 = 1;
const POWER_N: i32 = 2;
const RESET: i32 = 4;
const INT: i32 = 10;
const TIMEOUT_MS: i32 = 10;

fn output(pin: i32, high: bool) -> io::Result<()> {
    // SAFETY: Only the four output-capable X4 pins above are used. Preload
    // the level before enabling the driver and releasing any retained hold.
    unsafe {
        esp!(sys::gpio_set_level(pin, high.into())).map_err(io::Error::other)?;
        let config = sys::gpio_config_t {
            pin_bit_mask: 1 << pin,
            mode: sys::gpio_mode_t_GPIO_MODE_OUTPUT,
            ..Default::default()
        };
        esp!(sys::gpio_config(&config)).map_err(io::Error::other)?;
        esp!(sys::gpio_hold_dis(pin)).map_err(io::Error::other)
    }
}

fn float(pin: i32) -> io::Result<()> {
    let config = sys::gpio_config_t {
        pin_bit_mask: 1 << pin,
        mode: sys::gpio_mode_t_GPIO_MODE_INPUT,
        ..Default::default()
    };
    // SAFETY: IDF consumes this single-pin configuration synchronously.
    unsafe { esp!(sys::gpio_config(&config)) }.map_err(io::Error::other)
}

pub(super) struct Hardware {
    bus: sys::i2c_master_bus_handle_t,
    device: sys::i2c_master_dev_handle_t,
    #[cfg(feature = "x4-daily")]
    gauge: sys::i2c_master_dev_handle_t,
    #[cfg(feature = "x4-connected")]
    rtc: sys::i2c_master_dev_handle_t,
}

impl Hardware {
    pub(super) fn open() -> io::Result<Self> {
        // Daily owns this rail from app_main through sleep.
        #[cfg(not(feature = "x4-daily"))]
        output(LATCH, true)?;
        let mut hardware = Self {
            bus: ptr::null_mut(),
            device: ptr::null_mut(),
            #[cfg(feature = "x4-daily")]
            gauge: ptr::null_mut(),
            #[cfg(feature = "x4-connected")]
            rtc: ptr::null_mut(),
        };
        output(POWER_N, false)?;
        thread::sleep(Duration::from_millis(50));

        let mut config = sys::i2c_master_bus_config_t {
            i2c_port: 0,
            sda_io_num: 39,
            scl_io_num: 38,
            glitch_ignore_cnt: 7,
            ..Default::default()
        };
        config.__bindgen_anon_1.clk_source = sys::soc_periph_i2c_clk_src_t_I2C_CLK_SRC_DEFAULT;
        config.flags.set_enable_internal_pullup(1);
        let mut bus = ptr::null_mut();
        // SAFETY: No asynchronous transfers. The returned bus is owned
        // here and released after any attached device in Drop.
        unsafe { esp!(sys::i2c_new_master_bus(&config, &mut bus)) }.map_err(io::Error::other)?;
        hardware.bus = bus;
        Ok(hardware)
    }

    pub(super) fn reset(&mut self, alternate: bool) -> io::Result<()> {
        output(RESET, false)?;
        output(INT, alternate)?;
        thread::sleep(Duration::from_millis(10));
        // SAFETY: GPIO4 is a configured output. Keep INT at its select
        // level for the full 10 + 50 ms while the controller self-loads.
        unsafe { esp!(sys::gpio_set_level(RESET, 1)) }.map_err(io::Error::other)?;
        thread::sleep(Duration::from_millis(60));
        float(INT)?;
        thread::sleep(Duration::from_millis(50));
        Ok(())
    }

    pub(super) fn attach(&mut self, address: u16) -> io::Result<()> {
        self.device = self.add_device(address)?;
        Ok(())
    }

    fn add_device(&mut self, address: u16) -> io::Result<sys::i2c_master_dev_handle_t> {
        let config = sys::i2c_device_config_t {
            dev_addr_length: sys::i2c_addr_bit_len_t_I2C_ADDR_BIT_LEN_7,
            device_address: address,
            scl_speed_hz: 400_000,
            ..Default::default()
        };
        let mut device = ptr::null_mut();
        // SAFETY: Synchronous device on the owned live master bus.
        unsafe {
            esp!(sys::i2c_master_bus_add_device(
                self.bus,
                &config,
                &mut device
            ))
        }
        .map_err(io::Error::other)?;
        Ok(device)
    }

    pub(super) fn detach(&mut self) -> io::Result<()> {
        if !self.device.is_null() {
            // SAFETY: No outstanding I/O, handle is cleared after removal.
            unsafe { esp!(sys::i2c_master_bus_rm_device(self.device)) }
                .map_err(io::Error::other)?;
            self.device = ptr::null_mut();
        }
        Ok(())
    }

    pub(super) fn read(&mut self, register: u16, bytes: &mut [u8]) -> io::Result<()> {
        Self::read_register(self.device, &register.to_be_bytes(), bytes)
    }

    #[cfg(feature = "x4-daily")]
    pub(super) fn gauge_read(&mut self, register: u8) -> io::Result<u8> {
        // Attach lazily and keep the GT911 handle intact even on a NACK.
        // CW2017 takes a single register index, unlike the GT911.
        if self.gauge.is_null() {
            self.gauge = self.add_device(0x63)?;
        }
        let mut byte = [0];
        Self::read_register(self.gauge, &[register], &mut byte)?;
        Ok(byte[0])
    }

    #[cfg(feature = "x4-daily")]
    pub(super) fn input_level(&self, pin: i32) -> io::Result<i32> {
        float(pin)?;
        // SAFETY: The STAT pin is now configured as a floating input.
        Ok(unsafe { sys::gpio_get_level(pin) })
    }

    fn read_register(
        device: sys::i2c_master_dev_handle_t,
        reg: &[u8],
        bytes: &mut [u8],
    ) -> io::Result<()> {
        // SAFETY: Called only while attached. Both slices live through the
        // synchronous repeated-start transaction and specify their lengths.
        unsafe {
            esp!(sys::i2c_master_transmit_receive(
                device,
                reg.as_ptr(),
                reg.len(),
                bytes.as_mut_ptr(),
                bytes.len(),
                TIMEOUT_MS
            ))
        }
        .map_err(io::Error::other)
    }

    pub(super) fn write(&mut self, bytes: &[u8; 3]) -> io::Result<()> {
        // SAFETY: Only the status clear, sent synchronously while attached.
        unsafe {
            esp!(sys::i2c_master_transmit(
                self.device,
                bytes.as_ptr(),
                bytes.len(),
                TIMEOUT_MS
            ))
        }
        .map_err(io::Error::other)
    }

    pub(super) fn now_ms(&self) -> u64 {
        // SAFETY: The monotonic timer is available after app_main.
        unsafe { sys::esp_timer_get_time() as u64 / 1000 }
    }
}

#[cfg(feature = "x4-connected")]
impl super::super::clock::Calendar for Hardware {
    fn snapshot(&mut self) -> io::Result<[u8; 9]> {
        if self.rtc.is_null() {
            self.rtc = self.add_device(0x51)?;
        }
        let mut bytes = [0; 9];
        Self::read_register(self.rtc, &[0], &mut bytes)?;
        Ok(bytes)
    }

    fn write_calendar(&mut self, fields: [u8; 7]) -> io::Result<()> {
        if self.rtc.is_null() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let mut bytes = [0x02; 8];
        bytes[1..].copy_from_slice(&fields);
        // SAFETY: The main task owns this live handle and the synchronous
        // transaction covers exactly the seven UTC registers 0x02..0x08.
        unsafe {
            esp!(sys::i2c_master_transmit(
                self.rtc,
                bytes.as_ptr(),
                bytes.len(),
                TIMEOUT_MS
            ))
        }
        .map_err(io::Error::other)
    }
}

impl Drop for Hardware {
    fn drop(&mut self) {
        #[cfg(feature = "x4-daily")]
        if !self.gauge.is_null() {
            // SAFETY: Only synchronous reads, and the bus is still live.
            unsafe { sys::i2c_master_bus_rm_device(self.gauge) };
        }
        #[cfg(feature = "x4-connected")]
        if !self.rtc.is_null() {
            // SAFETY: Exclusive owner. All transfers are synchronous.
            unsafe { sys::i2c_master_bus_rm_device(self.rtc) };
        }
        let _ = self.detach();
        if !self.bus.is_null() {
            // SAFETY: This instance exclusively owns this bus, with synchronous I/O.
            unsafe {
                sys::i2c_del_master_bus(self.bus);
            }
        }
        let _ = float(INT);
        let _ = float(RESET);
        let _ = output(POWER_N, true);
    }
}
