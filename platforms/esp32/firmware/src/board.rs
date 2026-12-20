//! ESP32-S3-ePaper-3.97 only. SPI2 and I²C0 are exclusive to the demo.
use esp_idf_sys::{self as sys, EspError, esp};
use sinopia_esp32::waveshare::Bus;
use std::{ptr, thread, time::Duration};

const CS: i32 = 10;
const DC: i32 = 9;
const RESET: i32 = 46;
const BUSY: i32 = 3;
const UP: i32 = 4;
const MIDDLE: i32 = 5;
const DOWN: i32 = 6;
const SPI: sys::spi_host_device_t = sys::spi_host_device_t_SPI2_HOST;

/// The input task owns these pins independently of the display buses.
pub struct Keys;

impl Keys {
    pub fn open() -> Result<Self, EspError> {
        let config = sys::gpio_config_t {
            pin_bit_mask: (1 << UP) | (1 << MIDDLE) | (1 << DOWN),
            mode: sys::gpio_mode_t_GPIO_MODE_INPUT,
            pull_up_en: sys::gpio_pullup_t_GPIO_PULLUP_ENABLE,
            ..Default::default()
        };
        // SAFETY: IDF consumes the configuration synchronously. These pins
        // are independent of the display, SDMMC, PMIC and boot button.
        unsafe { esp!(sys::gpio_config(&config))? };
        Ok(Self)
    }

    pub fn pressed(&self) -> (bool, bool, bool) {
        // SAFETY: All three active-low inputs stay configured while sampling.
        unsafe {
            (
                sys::gpio_get_level(UP) == 0,
                sys::gpio_get_level(MIDDLE) == 0,
                sys::gpio_get_level(DOWN) == 0,
            )
        }
    }
}

pub struct Board {
    i2c: sys::i2c_master_bus_handle_t,
    pmic: sys::i2c_master_dev_handle_t,
    spi: sys::spi_device_handle_t,
    spi_initialized: bool,
}

impl Board {
    pub fn open() -> Result<Self, EspError> {
        let mut board = Self {
            i2c: ptr::null_mut(),
            pmic: ptr::null_mut(),
            spi: ptr::null_mut(),
            spi_initialized: false,
        };
        let mut i2c = sys::i2c_master_bus_config_t {
            i2c_port: 0,
            sda_io_num: 41,
            scl_io_num: 42,
            glitch_ignore_cnt: 7,
            ..Default::default()
        };
        i2c.__bindgen_anon_1.clk_source = sys::soc_periph_i2c_clk_src_t_I2C_CLK_SRC_DEFAULT;
        i2c.flags.set_enable_internal_pullup(1);
        let pmic = sys::i2c_device_config_t {
            dev_addr_length: sys::i2c_addr_bit_len_t_I2C_ADDR_BIT_LEN_7,
            device_address: 0x34,
            scl_speed_hz: 100_000,
            ..Default::default()
        };
        let outputs = sys::gpio_config_t {
            pin_bit_mask: (1 << RESET) | (1 << DC) | (1 << CS),
            mode: sys::gpio_mode_t_GPIO_MODE_OUTPUT,
            ..Default::default()
        };
        let input = sys::gpio_config_t {
            pin_bit_mask: 1 << BUSY,
            mode: sys::gpio_mode_t_GPIO_MODE_INPUT,
            pull_down_en: sys::gpio_pulldown_t_GPIO_PULLDOWN_ENABLE,
            ..Default::default()
        };
        let mut bus = sys::spi_bus_config_t {
            sclk_io_num: 11,
            data4_io_num: -1,
            data5_io_num: -1,
            data6_io_num: -1,
            data7_io_num: -1,
            ..Default::default()
        };
        bus.__bindgen_anon_1.mosi_io_num = 12;
        bus.__bindgen_anon_2.miso_io_num = -1;
        bus.__bindgen_anon_3.quadwp_io_num = -1;
        bus.__bindgen_anon_4.quadhd_io_num = -1;
        let device = sys::spi_device_interface_config_t {
            clock_speed_hz: 4_000_000,
            mode: 0,
            spics_io_num: -1, // Manual CS so it can be parked low with power off.
            flags: sys::SPI_DEVICE_HALFDUPLEX,
            queue_size: 1,
            ..Default::default()
        };

        // SAFETY: IDF consumes these configs synchronously. Each output handle
        // belongs to this instance and is released in reverse order on drop.
        unsafe {
            esp!(sys::i2c_new_master_bus(&i2c, &mut board.i2c))?;
            esp!(sys::i2c_master_bus_add_device(
                board.i2c,
                &pmic,
                &mut board.pmic
            ))?;
            esp!(sys::gpio_config(&outputs))?;
            esp!(sys::gpio_config(&input))?;
            esp!(sys::spi_bus_initialize(
                SPI,
                &bus,
                sys::spi_common_dma_t_SPI_DMA_DISABLED
            ))?;
            board.spi_initialized = true;
            esp!(sys::spi_bus_add_device(SPI, &device, &mut board.spi))?;
        }
        Ok(board)
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        // SAFETY: No outstanding transfers. Only release acquired resources,
        // including when initialization failed halfway through.
        unsafe {
            if !self.spi.is_null() {
                sys::spi_bus_remove_device(self.spi);
            }
            if self.spi_initialized {
                sys::spi_bus_free(SPI);
            }
            if !self.pmic.is_null() {
                sys::i2c_master_bus_rm_device(self.pmic);
            }
            if !self.i2c.is_null() {
                sys::i2c_del_master_bus(self.i2c);
            }
        }
    }
}

fn level(pin: i32, high: bool) -> Result<(), EspError> {
    // SAFETY: The caller uses one of the three configured GPIO outputs.
    unsafe { esp!(sys::gpio_set_level(pin, high.into())) }
}

impl Bus for Board {
    type Error = EspError;

    fn read_pmic(&mut self, register: u8) -> Result<u8, EspError> {
        let mut value = 0;
        // SAFETY: Both bytes remain live for this blocking I²C operation.
        unsafe {
            esp!(sys::i2c_master_transmit_receive(
                self.pmic, &register, 1, &mut value, 1, 100
            ))
            .inspect_err(|_| println!("AXP2101 read failed register={register:#04x}"))?;
        }
        Ok(value)
    }

    fn write_pmic(&mut self, register: u8, value: u8) -> Result<(), EspError> {
        let bytes = [register, value];
        // SAFETY: No async callbacks registered, so IDF consumes the bytes here.
        unsafe {
            esp!(sys::i2c_master_transmit(
                self.pmic,
                bytes.as_ptr(),
                bytes.len(),
                100
            ))
            .inspect_err(|_| println!("AXP2101 write failed register={register:#04x}"))
        }
    }

    fn reset_level(&mut self, high: bool) -> Result<(), EspError> {
        level(CS, true)?;
        level(RESET, high)
    }

    fn busy(&self) -> bool {
        // SAFETY: BUSY is configured as an input during open.
        unsafe { sys::gpio_get_level(BUSY) != 0 }
    }

    fn write(&mut self, data: bool, bytes: &[u8]) -> Result<(), EspError> {
        let mut transfer = sys::spi_transaction_t {
            length: bytes.len() * 8,
            ..Default::default()
        };
        transfer.__bindgen_anon_1.tx_buffer = bytes.as_ptr().cast();
        level(DC, data)?;
        level(CS, false)?;
        // SAFETY: Non-DMA polling copies the bytes into the FIFO and finishes
        // before returning. Neither the slice nor descriptor escapes this call.
        let result = unsafe { esp!(sys::spi_device_polling_transmit(self.spi, &mut transfer)) };
        result
            .inspect_err(|_| println!("SSD1677 transfer failed data={data} bytes={}", bytes.len()))
            .and(level(CS, true))
    }

    fn park(&mut self) -> Result<(), EspError> {
        level(RESET, false)
            .and(level(DC, false))
            .and(level(CS, false))
    }

    fn now_ms(&self) -> u64 {
        // SAFETY: The monotonic ESP timer is initialized before app_main.
        unsafe { sys::esp_timer_get_time() as u64 / 1000 }
    }

    fn delay_ms(&mut self, ms: u32) {
        if ms < 10 {
            // SAFETY: Keep the short reset pulse independent of the RTOS tick.
            unsafe { sys::esp_rom_delay_us(ms * 1000) }
        } else {
            thread::sleep(Duration::from_millis(ms.into()));
        }
    }
}
