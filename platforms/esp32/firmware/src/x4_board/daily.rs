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
    fn sample(&mut self, phase: &str, seq: u64, light: (u8, u8)) {
        let battery = self.touch.as_mut().and_then(touch::Touch::battery);
        println!(
            "X4 sample phase={phase} seq={seq} battery={battery:?} lamp={} light={light:?}",
            self.lamp.is_some()
        );
    }
}

impl Host for Board {
    #[cfg(not(test))]
    fn storage(&self) -> Option<(u64, u64)> {
        super::card::capacity()
    }
    fn usb(&mut self) -> Option<&mut dyn UsbSerial> {
        Some(&mut self.usb)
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
    x4::{Event, UI_FONT, daily::sleep_screen},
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

#[cfg(not(test))]
fn read(panel: &mut Panel<Pins>, card: &Card, board: &mut Board) -> crate::Result<()> {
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
    }
    // One number per acknowledged redraw. Missing complete triples of
    // refresh/step/report are otherwise invisible to an offline checker.
    let mut seq = 0_u64;
    board.sample("start", seq, reader.levels());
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
    crate::memory::checkpoint("daily-ready");
    let mut next_input = 0;
    loop {
        let serial = board.usb.wait(reader.usb_active());
        if !serial {
            std::thread::sleep(std::time::Duration::from_millis(Buttons::POLL_MS));
        }
        let now = panel.0.now_ms();
        // A USB interrupt may wake us several times per button interval.
        // Keep touch and the fallback key debouncer at their normal rate.
        let fresh = if !serial || now >= next_input {
            next_input = now.saturating_add(Buttons::POLL_MS);
            sample(&mut board.touch)
        } else {
            None
        };
        let action = match keyboard.next(fresh) {
            Some(action) => action,
            None if reader.loading() => Input::Reader(Event::Poll),
            None => continue,
        };
        let light_before = reader.levels();
        let step = keyboard.step(&mut reader, board, panel, action, &mut sample)?;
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
        if step.sleep {
            // Reader returns true only after checkpoint and light save.
            // Card close and the sleep display still have to succeed.
            board.sample("checkpoint", seq + 1, reader.levels());
            return Ok(());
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
                    Input::Reader(Event::Touch(_)) => "touch",
                    Input::Reader(_) => "poll",
                    Input::Home => "home",
                    Input::FrontlightOn => "frontlight",
                    Input::Settings => "settings",
                    Input::Sleep => "sleep-blocked",
                },
            );
            if !reader.usb_active() {
                crate::memory::checkpoint("daily-input");
            }
        } else if action == Input::FrontlightOn && reader.levels() != light_before {
            report(&reader, "frontlight");
        }
    }
}

#[cfg(not(test))]
pub(super) fn run() -> crate::Result<()> {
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
    read(&mut panel, &card, &mut board)?;
    card.close()?;
    let message = sleep_screen(&board)?;
    drop(board);
    panel.present(&message)?;
    println!("X4 sleep card=closed");
    Ok(())
}
