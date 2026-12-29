//! Physical peripherals for the shared daily reader. Own each handle on
//! one task and drop the reader before unmounting or arming EXT1.
use super::{Bus, Panel, power, touch};
use sinopia_esp32::x4::daily::{Host, Input, Reader, UsbSerial};
use std::io;

mod input;
mod usb;
pub(crate) use input::keyboard::Keyboard;
#[cfg(feature = "x4-connected")]
mod review;

pub(super) struct Board {
    // Drop (cancel and join) before the peripherals or mounted volume.
    #[cfg(feature = "x4-connected")]
    review: review::Worker,
    usb: usb::Serial,
    lamp: Option<power::Light>,
    touch: Option<touch::Touch>,
}

impl Board {
    pub(super) fn open() -> Self {
        Self {
            #[cfg(feature = "x4-connected")]
            review: review::Worker::default(),
            usb: usb::Serial::default(),
            lamp: power::Light::open().ok(),
            touch: touch::Touch::open().ok(),
        }
    }

    // Sample only at the boundaries of a run. The shared gauge driver
    // validates the reading and returns None when it is unavailable.
    #[cfg(not(test))]
    fn sample(&mut self, phase: &str, seq: u64, light: (u8, u8)) -> Option<(u8, bool)> {
        let battery = self.touch.as_mut().and_then(touch::Touch::battery);
        println!(
            "X4 sample phase={phase} seq={seq} battery={battery:?} lamp={} light={light:?}",
            self.lamp.is_some()
        );
        battery
    }
}

impl Host for Board {
    #[cfg(not(test))]
    fn storage(&self) -> Option<(u64, u64)> {
        super::card::capacity()
    }
    fn supports_usb_drive(&self) -> bool {
        cfg!(feature = "x4-tailnet")
    }
    fn usb(&mut self) -> Option<&mut dyn UsbSerial> {
        Some(&mut self.usb)
    }

    #[cfg(not(test))]
    fn prerender_memory_available(&self) -> bool {
        crate::memory::prerender_memory_available()
    }
    #[cfg(not(test))]
    fn cover_memory_available(&self) -> bool {
        crate::memory::cover_memory_available()
    }
    fn has_catalog(&self) -> bool {
        cfg!(feature = "x4-connected")
    }
    #[cfg(feature = "x4-connected")]
    fn reviewer(&mut self) -> Option<&mut dyn sinopia_esp32::x4::daily::Reviewer> {
        Some(&mut self.review)
    }

    fn light(&mut self, brightness: u8, warmth: u8) -> io::Result<()> {
        self.lamp
            .as_mut()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))
            .and_then(|lamp| lamp.set(brightness, warmth))
            .inspect_err(|_| println!("X4 frontlight apply failed"))
    }

    fn battery(&mut self) -> Option<(u8, bool)> {
        let battery = self.touch.as_mut().and_then(touch::Touch::battery);
        println!("X4 settings battery={battery:?}");
        battery
    }

    #[cfg(not(test))]
    fn check_frame(&self, pixels: &[u8]) -> io::Result<()> {
        if crate::memory::in_psram(pixels) {
            Ok(())
        } else {
            Err(io::Error::other("X4 frame outside PSRAM"))
        }
    }
}

#[cfg(not(test))]
use super::{card::Card, pins::Pins};
#[cfg(not(test))]
use sinopia_core::{Display, Frame};
#[cfg(not(test))]
use sinopia_esp32::{
    waveshare::Buttons,
    x4::{Event, UI_FONT, daily::diagnostics::Kind},
};

#[cfg(not(test))]
fn report(reader: &Reader<'_>, input: &str) {
    let session = reader.app().session();
    println!(
        "X4 {input} shelf={} overlay={} turns={} size={} light={:?} anchor={:?}",
        session.library_open(),
        reader.app().sleeping(),
        session.tools().totals().turns,
        session.screen().size(),
        reader.levels(),
        session.displayed()
    );
}

// The connected profile seeds system time from the ticking RTC when
// available. Never start the radio or read the shared bus for diagnostics.
fn battery_sample(
    sleep: bool,
    battery: Option<(u8, bool)>,
    now: std::time::SystemTime,
) -> [u32; 4] {
    let utc = now
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
        .filter(|s| (1_704_067_200..4_102_444_800).contains(s))
        .unwrap_or(0);
    let (level, charging) = battery.unwrap_or((255, false));
    [sleep.into(), level.into(), charging.into(), utc as u32]
}

#[cfg(not(test))]
enum Exit {
    Sleep(Frame),
    #[cfg(feature = "x4-tailnet")]
    Drive(Frame),
}

#[cfg(not(test))]
fn read(
    panel: &mut Panel<Pins>,
    card: &Card,
    board: &mut Board,
    boot: bool,
) -> crate::Result<Exit> {
    let opened = panel.0.now_ms();
    #[cfg(feature = "x4-connected")]
    let start = board
        .touch
        .as_mut()
        .and_then(|t| Some((super::clock::read(t.calendar())?, std::time::Instant::now())));
    let mut reader = Reader::open(card.root(), board)?;
    reader.start(panel)?;
    #[cfg(feature = "x4-connected")]
    {
        let utc = start.and_then(|(first, instant)| {
            let second = super::clock::read(board.touch.as_mut()?.calendar())?;
            let date = crate::descriptor::esp_app_desc.date.map(|b| b as u8);
            super::clock::ticking(first, second, instant.elapsed(), &date)
        });
        super::network::seed_clock(utc);
        reader.clock_ready();
    }
    // One number per acknowledged redraw. Missing complete triples of
    // refresh/step/report are otherwise invisible to an offline checker.
    let mut seq = 0_u64;
    let start_level = board.sample("start", seq, reader.levels());
    touch::after_refresh(&mut board.touch);
    let keys = input::Poller::start(Pins::daily_levels);
    keys.set_sleep(reader.sleep_minutes());
    panel.set_refresh(reader.refresh_pages());
    let mut keyboard = Keyboard::default();
    let mut home = input::HomeTap::default();
    let mut sample = |device: &mut Option<touch::Touch>| {
        let (key, suppress) = keys.take(Pins::daily_levels);
        let gesture = touch::sample(device, suppress);
        if gesture.is_some() {
            keys.activity();
        }
        if suppress {
            home = input::HomeTap::default();
            return key;
        }
        home.sample(std::time::Instant::now(), gesture.map(Input::from_touch))
    };
    println!(
        "X4 daily ready touch={} light={} entries={} open_ms={}",
        board.touch.is_some(),
        board.lamp.is_some(),
        reader
            .app()
            .session()
            .shelf()
            .map_or(0, |s| s.books().len()),
        panel.0.now_ms().saturating_sub(opened)
    );
    report(&reader, "start");
    let memory = crate::memory::checkpoint_sample("daily-ready");
    if reader.diagnostics_enabled() {
        let battery = battery_sample(false, start_level, std::time::SystemTime::now());
        if boot {
            let (reset, wake) = power::boot_cause();
            reader.record_diagnostic(Kind::Boot, [reset, wake, battery[3], 0]);
        }
        reader.record_diagnostic(Kind::Battery, battery);
        reader.record_diagnostic(Kind::Memory, memory);
        if board.touch.is_none() {
            reader.record_diagnostic(Kind::Touch, [0; 4]);
        }
        reader.flush_diagnostics();
    }
    let mut turns = 0_u8;
    let mut next_input = 0;
    let mut index_pacer = input::IndexPacer::default();
    let mut idle_at = Some(panel.0.now_ms().saturating_add(500));
    loop {
        let serial = board.usb.wait(reader.usb_active());
        let validating = reader.app().session().tools().loading();
        if !serial && index_pacer.should_sleep(validating) {
            std::thread::sleep(std::time::Duration::from_millis(Buttons::POLL_MS));
        }
        let now = panel.0.now_ms();
        // USB and validation can both advance several times per button interval.
        // Keep touch and the fallback key debouncer at their normal rate.
        let fresh = if (!serial && !validating) || now >= next_input {
            next_input = now.saturating_add(Buttons::POLL_MS);
            if let Some(device) = &mut board.touch {
                device.selecting = reader.selecting();
            }
            sample(&mut board.touch)
        } else {
            None
        };
        // Drain transitions even on idle polls. A controller that never
        // recovers costs one event regardless of how often it retries.
        if let Some(touch) = &mut board.touch {
            let (failed, recovered) = touch.take_retry();
            if failed {
                reader.record_diagnostic(Kind::Touch, [0, 1, 0, 0]);
            }
            if recovered > 0 {
                reader.record_diagnostic(Kind::Touch, [1, recovered.into(), 0, 0]);
            }
        }
        let action = match keyboard.next(fresh) {
            Some(action) => action,
            None if reader.loading() => Input::Reader(Event::Poll),
            None => {
                if idle_at.is_some_and(|at| now >= at)
                    && !keys.held()
                    && !board.touch.as_ref().is_some_and(touch::Touch::tracking)
                {
                    idle_at = reader
                        .idle(board)
                        .then(|| panel.0.now_ms().saturating_add(50));
                }
                continue;
            }
        };
        let light_before = reader.levels();
        let step = keyboard.step(&mut reader, board, panel, action, &mut sample)?;
        idle_at = Some(panel.0.now_ms().saturating_add(500));
        #[cfg(feature = "x4-connected")]
        if let Some(utc) = super::network::take_network_time() {
            if board
                .touch
                .as_mut()
                .is_some_and(|t| super::clock::store(t.calendar(), utc))
            {
                println!("X4 clock rtc-updated");
            } else {
                println!("X4 clock rtc-write-failed");
            }
        }
        #[cfg(feature = "x4-tailnet")]
        if reader.drive_requested() {
            return Ok(Exit::Drive(reader.into_drive_screen()?));
        }
        if step.sleep {
            // Reader returns true only after checkpoint and light save.
            // Card close and the sleep display still have to succeed.
            let level = board.sample("checkpoint", seq + 1, reader.levels());
            if reader.diagnostics_enabled() {
                reader.record_diagnostic(
                    Kind::Battery,
                    battery_sample(true, level, std::time::SystemTime::now()),
                );
            }
            return Ok(Exit::Sleep(reader.into_sleep_screen(board)));
        }
        if let Some((start, end)) = step.presented {
            let turn = step.turn;
            let done = panel.0.now_ms();
            keys.set_sleep(reader.sleep_minutes());
            panel.set_refresh(reader.refresh_pages());
            keys.after_refresh(step.edit || (turn && reader.reading()));
            seq += 1;
            println!(
                "X4 step before_ms={} after_ms={} total_ms={} seq={seq} turn={turn}",
                start.saturating_sub(now),
                done.saturating_sub(end),
                done.saturating_sub(now)
            );
            if !step.edit {
                touch::after_refresh(&mut board.touch);
            }
            report(
                &reader,
                match action {
                    Input::Reader(Event::Button(_)) => "button",
                    Input::Reader(Event::Touch(_) | Event::Drag(..)) => "touch",
                    Input::Reader(Event::HoldHome) => "home-hold",
                    Input::Reader(_) => "poll",
                    Input::Home => "home",
                    Input::ToggleFrontlight => "frontlight",
                    Input::Settings => "settings",
                    Input::Sleep => "sleep-blocked",
                },
            );
            if !reader.usb_active() {
                let memory = crate::memory::checkpoint_sample("daily-input");
                if let Some(sample) = step.turn_sample(done.saturating_sub(now)) {
                    reader.record_diagnostic(Kind::Turn, sample);
                    turns = turns.wrapping_add(1);
                    if turns.is_multiple_of(8) {
                        reader.record_diagnostic(Kind::Memory, memory);
                    }
                }
            }
        } else if action == Input::ToggleFrontlight && reader.levels() != light_before {
            report(&reader, "frontlight");
        }
    }
}

#[cfg(not(test))]
pub(super) fn run(boot: bool) -> crate::Result<()> {
    let mut panel = Panel::open(Pins::open()?, true)?.ok_or("X4 display unavailable")?;
    // Switch only after both GPIO ID reads, never for an unknown panel.
    panel.0.enable_spi()?;
    if cfg!(feature = "x4-fast") {
        panel.enable_differential();
    }
    panel.0.enable_keys()?;
    let card = match Card::mount() {
        Ok(card) => card,
        Err(error) => {
            println!("X4 card unavailable: {error}");
            let mut message =
                Frame::with_format(480, 800, sinopia_core::PixelFormat::Mono1, 48_000)?;
            sinopia_core::controls::draw_list(
                &mut message,
                UI_FONT,
                "Check SD card",
                &["Insert a FAT card with EPUBs", "Press Power to retry"],
                0,
            )?;
            panel.present(&message)?;
            return Ok(());
        }
    };
    println!("X4 card mounted");
    let mut board = Board::open();
    let message = read(&mut panel, &card, &mut board, boot)?;
    drop(board);
    card.close()?;
    match message {
        Exit::Sleep(frame) => {
            panel.present(&frame)?;
            println!("X4 sleep card=closed");
        }
        #[cfg(feature = "x4-tailnet")]
        Exit::Drive(frame) => {
            panel.present(&frame)?;
            drop(frame);
            // SAFETY: The reader, worker, USB serial and FAT handles are
            // gone. The main task owns SDMMC and USB through restart.
            #[allow(unsafe_code)]
            unsafe {
                unsafe extern "C" {
                    fn sinopia_usb_drive() -> !;
                }
                sinopia_usb_drive()
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn diagnostic_battery_distinguishes_unknowns_and_preserves_legitimate_zero() {
    use std::time::{Duration, UNIX_EPOCH};
    for utc in [0, 1_704_067_199, 4_102_444_800] {
        assert_eq!(
            battery_sample(false, None, UNIX_EPOCH + Duration::from_secs(utc)),
            [0, 255, 0, 0]
        );
    }
    let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    assert_eq!(
        battery_sample(false, Some((0, true)), now),
        [0, 0, 1, 1_800_000_000]
    );
    assert_eq!(
        battery_sample(true, Some((53, false)), now),
        [1, 53, 0, 1_800_000_000]
    );
}
