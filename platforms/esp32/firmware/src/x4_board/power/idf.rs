//! FreeInk X4 Pro stock 7.0.8 profile, ESP-IDF 5.5.5 on ESP32-S3.
use esp_idf_sys::{self as sys, esp};
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

const POWER: i32 = 3;
const PINS: [i32; 2] = [8, 9]; // cool, warm, both active high
const CHANNELS: [sys::ledc_channel_t; 2] = [
    sys::ledc_channel_t_LEDC_CHANNEL_4,
    sys::ledc_channel_t_LEDC_CHANNEL_5,
];
const MODE: sys::ledc_mode_t = sys::ledc_mode_t_LEDC_LOW_SPEED_MODE;
const TIMER: sys::ledc_timer_t = sys::ledc_timer_t_LEDC_TIMER_2;
const TIMER_CONFIG: sys::ledc_timer_config_t = sys::ledc_timer_config_t {
    speed_mode: MODE,
    timer_num: TIMER,
    duty_resolution: sys::ledc_timer_bit_t_LEDC_TIMER_10_BIT,
    freq_hz: 25_000,
    clk_cfg: sys::soc_periph_ledc_clk_src_legacy_t_LEDC_AUTO_CLK,
    deconfigure: false,
};

static CLAIMED: AtomicBool = AtomicBool::new(false);

pub(super) struct Pwm {
    timer: bool,
}

impl Pwm {
    pub(super) fn claim() -> io::Result<Self> {
        if CLAIMED.swap(true, Ordering::AcqRel) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Ok(Self { timer: false })
    }

    pub(super) fn start(&mut self) -> io::Result<()> {
        let outputs = sys::gpio_config_t {
            pin_bit_mask: (1 << PINS[0]) | (1 << PINS[1]),
            mode: sys::gpio_mode_t_GPIO_MODE_OUTPUT,
            ..Default::default()
        };
        // SAFETY: Exclusive LED pads. Preload low, return to the digital
        // mux and release the two RTC holds before routing zero-duty PWM.
        unsafe {
            for pin in PINS {
                esp!(sys::gpio_set_level(pin, 0)).map_err(io::Error::other)?;
            }
            esp!(sys::gpio_config(&outputs)).map_err(io::Error::other)?;
            esp!(sys::ledc_timer_config(&TIMER_CONFIG)).map_err(io::Error::other)?;
            self.timer = true;
            for (gpio_num, channel) in PINS.into_iter().zip(CHANNELS) {
                esp!(sys::gpio_hold_dis(gpio_num)).map_err(io::Error::other)?;
                let config = sys::ledc_channel_config_t {
                    speed_mode: MODE,
                    timer_sel: TIMER,
                    gpio_num,
                    channel,
                    duty: 0,
                    ..Default::default()
                };
                esp!(sys::ledc_channel_config(&config)).map_err(io::Error::other)?;
            }
        }
        Ok(())
    }

    pub(super) fn write(&mut self, index: usize, duty: u32) -> io::Result<()> {
        let channel = CHANNELS[index];
        // SAFETY: The light owns both channels. Wait two 40 us periods
        // for the update to latch before increasing the other channel.
        unsafe {
            esp!(sys::ledc_set_duty(MODE, channel, duty)).map_err(io::Error::other)?;
            esp!(sys::ledc_update_duty(MODE, channel)).map_err(io::Error::other)?;
            sys::esp_rom_delay_us(80);
            if sys::ledc_get_duty(MODE, channel) != duty {
                return Err(io::Error::other("X4 frontlight duty did not latch"));
            }
        }
        Ok(())
    }

    pub(super) fn stop(&mut self) {
        // SAFETY: Only stop channels when the LEDC timer was initialized.
        // Always try both, including after partial channel setup.
        if self.timer {
            unsafe {
                for channel in CHANNELS {
                    let _ = sys::ledc_stop(MODE, channel, 0);
                }
                if sys::ledc_timer_pause(MODE, TIMER) == sys::ESP_OK {
                    let _ = sys::ledc_timer_config(&sys::ledc_timer_config_t {
                        deconfigure: true,
                        ..TIMER_CONFIG
                    });
                }
            }
        }
        if let Err(error) = park_lights() {
            println!("X4 frontlight cleanup failed: {error}");
        }
    }
}

impl Drop for Pwm {
    fn drop(&mut self) {
        CLAIMED.store(false, Ordering::Release);
    }
}

fn park_lights() -> io::Result<()> {
    fn low(pin: i32) -> io::Result<()> {
        // SAFETY: GPIO8/9 are RTC outputs. Hold each low individually;
        // global pad isolation or hold could affect the USB pads.
        unsafe {
            // IDF counts each RTC init. Reset that count on sleep retries
            // while the existing per-pad hold keeps the output low.
            esp!(sys::rtc_gpio_deinit(pin)).map_err(io::Error::other)?;
            esp!(sys::rtc_gpio_init(pin)).map_err(io::Error::other)?;
            esp!(sys::rtc_gpio_set_level(pin, 0)).map_err(io::Error::other)?;
            esp!(sys::rtc_gpio_set_direction(
                pin,
                sys::rtc_gpio_mode_t_RTC_GPIO_MODE_OUTPUT_ONLY
            ))
            .map_err(io::Error::other)?;
            esp!(sys::rtc_gpio_hold_en(pin)).map_err(io::Error::other)
        }
    }
    low(PINS[0]).and(low(PINS[1]))
}

pub(crate) fn woke_by_power() -> bool {
    // SAFETY: Read the latched cause of the last boot. Only the Power
    // pad is selected by this firmware's EXT1 configuration.
    unsafe {
        sys::esp_sleep_get_wakeup_cause() == sys::esp_sleep_source_t_ESP_SLEEP_WAKEUP_EXT1
            && sys::esp_sleep_get_ext1_wakeup_status() == 1 << POWER
    }
}

#[derive(Default)]
pub(super) struct Wake {}

impl Wake {
    pub(super) fn released(&self) -> bool {
        // SAFETY: Pins::enable_keys configured GPIO3 as an input with pull-up.
        unsafe { sys::gpio_get_level(POWER) != 0 }
    }

    pub(super) fn arm(&mut self) -> io::Result<()> {
        // A failed Drop cannot report errors to its caller. Recheck both
        // pads before sleep, even when the light failed to open.
        park_lights()?;
        // SAFETY: GPIO3 alone is the active-low Power key. IDF 5.5.5
        // switches EXT1 to RTC input on entry and holds the pull when
        // RTC_PERIPH powers down. Leave the digital input live until then.
        unsafe {
            if !sys::esp_sleep_is_valid_wakeup_gpio(POWER) {
                return Err(io::Error::other("X4 Power is not wake capable"));
            }
            esp!(sys::rtc_gpio_pulldown_dis(POWER)).map_err(io::Error::other)?;
            esp!(sys::rtc_gpio_pullup_en(POWER)).map_err(io::Error::other)?;
            esp!(sys::esp_sleep_enable_ext1_wakeup(
                1 << POWER,
                sys::esp_sleep_ext1_wakeup_mode_t_ESP_EXT1_WAKEUP_ANY_LOW
            ))
            .map_err(io::Error::other)
        }
    }

    pub(super) fn settle(&self) {
        thread::sleep(Duration::from_millis(30));
    }

    pub(super) fn enter(&self) -> io::Result<()> {
        // SAFETY: EXT1 is armed. Allow the chip to reject a last-moment
        // key press rather than forcing entry with an asserted wake source.
        unsafe { esp!(sys::esp_deep_sleep_try_to_start()) }.map_err(io::Error::other)?;
        Err(io::Error::other("X4 deep sleep returned"))
    }

    pub(super) fn disarm(&self) -> io::Result<()> {
        let key = sys::gpio_config_t {
            pin_bit_mask: 1 << POWER,
            mode: sys::gpio_mode_t_GPIO_MODE_INPUT,
            pull_up_en: sys::gpio_pullup_t_GPIO_PULLUP_ENABLE,
            ..Default::default()
        };
        // SAFETY: Undo the EXT1 hold and mux after a rejected entry.
        unsafe {
            let disabled =
                sys::esp_sleep_disable_wakeup_source(sys::esp_sleep_source_t_ESP_SLEEP_WAKEUP_EXT1);
            esp!(sys::gpio_hold_dis(POWER)).map_err(io::Error::other)?;
            esp!(sys::gpio_config(&key)).map_err(io::Error::other)?;
            esp!(disabled).map_err(io::Error::other)
        }
    }
}
