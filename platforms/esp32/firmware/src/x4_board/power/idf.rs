//! FreeInk X4 Pro stock 7.0.8 profile, ESP-IDF 5.5.5 on ESP32-S3.
use esp_idf_sys::{self as sys, esp};
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use super::{LATCH, POWER, power_wake};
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

// Preload before switching the pad to output and releasing any RTC
// hold from the previous sleep. Never pulse the battery latch low.
fn drive_high(pin: i32) -> io::Result<()> {
    let config = sys::gpio_config_t {
        pin_bit_mask: 1 << pin,
        mode: sys::gpio_mode_t_GPIO_MODE_OUTPUT,
        ..Default::default()
    };
    // SAFETY: Only the board's latch, inactive peripheral gates and
    // panel reset use this helper. Their drivers are not running here.
    unsafe {
        esp!(sys::gpio_set_level(pin, 1)).map_err(io::Error::other)?;
        esp!(sys::gpio_config(&config)).map_err(io::Error::other)?;
        esp!(sys::gpio_hold_dis(pin)).map_err(io::Error::other)
    }
}

pub(crate) fn boot_cause() -> (u32, u32) {
    // SAFETY: Read-only IDF reset and wake reason codes. No pins change.
    unsafe { (sys::esp_reset_reason(), sys::esp_sleep_get_wakeup_cause()) }
}

pub(crate) fn start_board() -> io::Result<()> {
    drive_high(LATCH)?;
    // SAFETY: Only read the last reset and RTC wake records. External
    // power can cold boot the device without a Power key wake.
    unsafe {
        let (reset, cause) = boot_cause();
        let mask = sys::esp_sleep_get_ext1_wakeup_status();
        let power = power_wake(
            reset == sys::esp_reset_reason_t_ESP_RST_DEEPSLEEP,
            cause == sys::esp_sleep_source_t_ESP_SLEEP_WAKEUP_EXT1,
            mask,
        );
        println!("X4 power_wake={power} reset={reset} wake={cause} ext1={mask:#x}");
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Wake {}

impl Wake {
    pub(super) fn hold_high(&mut self, pin: i32) -> io::Result<()> {
        drive_high(pin)?;
        // SAFETY: These four pins are RTC-capable on S3. Use individual
        // pad holds only. Do not freeze USB, the boot strap or Power.
        unsafe { esp!(sys::rtc_gpio_hold_en(pin)) }.map_err(io::Error::other)
    }

    pub(super) fn released(&self) -> bool {
        // SAFETY: Pins::enable_keys configured GPIO3 as an input with pull-up.
        unsafe { sys::gpio_get_level(POWER) != 0 }
    }

    pub(super) fn arm(&mut self) -> io::Result<()> {
        // A failed Drop cannot report errors to its caller. Recheck both
        // pads before sleep, even when the light failed to open.
        park_lights()?;
        // SAFETY: GPIO3 alone is the active-low Power key. Keep the
        // RTC pull-up powered. IDF switches the pad to RTC input on
        // entry, leaving the digital release check live until then.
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
            .map_err(io::Error::other)?;
            if let Err(error) = esp!(sys::esp_sleep_pd_config(
                sys::esp_sleep_pd_domain_t_ESP_PD_DOMAIN_RTC_PERIPH,
                sys::esp_sleep_pd_option_t_ESP_PD_OPTION_ON,
            )) {
                self.disarm()?;
                return Err(io::Error::other(error));
            }
            Ok(())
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
            let domain = sys::esp_sleep_pd_config(
                sys::esp_sleep_pd_domain_t_ESP_PD_DOMAIN_RTC_PERIPH,
                sys::esp_sleep_pd_option_t_ESP_PD_OPTION_AUTO,
            );
            esp!(sys::gpio_hold_dis(POWER)).map_err(io::Error::other)?;
            esp!(sys::gpio_config(&key)).map_err(io::Error::other)?;
            esp!(disabled).map_err(io::Error::other)?;
            esp!(domain).map_err(io::Error::other)
        }
    }
}
