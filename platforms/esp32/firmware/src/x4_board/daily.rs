//! Physical peripherals for the shared daily reader. Own each handle on
//! one task and drop the reader before unmounting or arming EXT1.
use super::{power, touch};
use sinopia_esp32::x4::daily::Host;
use std::io;

mod input;
#[cfg(feature = "x4-connected")]
mod review;

pub(super) struct Board {
    // Drop (cancel and join) before the peripherals or mounted volume.
    #[cfg(feature = "x4-connected")]
    review: review::Worker,
    lamp: Option<power::Light>,
    touch: Option<touch::Touch>,
}

impl Board {
    pub(super) fn open() -> Self {
        Self {
            #[cfg(feature = "x4-connected")]
            review: review::Worker::default(),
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
use super::{Bus, Panel, card::Card, pins::Pins};
#[cfg(not(test))]
use sinopia_core::{Display, Frame};
#[cfg(not(test))]
use sinopia_esp32::{
    waveshare::Buttons,
    x4::{
        Event, UI_FONT,
        daily::{Input, Reader, sleep_screen},
    },
};

#[cfg(not(test))]
struct Timed<'a> {
    panel: &'a mut Panel<Pins>,
    presented: Option<(u64, u64)>,
    turn: bool,
}

#[cfg(not(test))]
impl Display for Timed<'_> {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        let start = self.panel.0.now_ms();
        if self.turn {
            self.panel.present_turn(frame)?;
        } else {
            self.panel.present(frame)?;
        }
        self.presented = Some((start, self.panel.0.now_ms()));
        Ok(())
    }
}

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
    let mut reader = Reader::open(card.root(), board)?;
    reader.start(panel)?;
    // One number per acknowledged redraw. Missing complete triples of
    // refresh/step/report are otherwise invisible to an offline checker.
    let mut seq = 0_u64;
    board.sample("start", seq, reader.levels());
    touch::after_refresh(&mut board.touch);
    let keys = input::Poller::start(Pins::daily_levels);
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
    loop {
        std::thread::sleep(std::time::Duration::from_millis(Buttons::POLL_MS));
        let now = panel.0.now_ms();
        let (key, suppress) = keys.take(Pins::daily_levels);
        let gesture = touch::sample(&mut board.touch, suppress);
        let action = match key.or_else(|| gesture.map(Input::from_touch)) {
            Some(action) => action,
            None if reader.loading() => Input::Reader(Event::Poll),
            None => continue,
        };
        if gesture.is_some() {
            keys.activity();
        }
        let turn = reader.is_page_turn(action);
        let mut timed = Timed {
            panel,
            presented: None,
            turn,
        };
        if reader.step(&mut timed, action, board)? {
            // Reader returns true only after checkpoint and light save.
            // Card close and the sleep display still have to succeed.
            board.sample("checkpoint", seq + 1, reader.levels());
            return Ok(());
        }
        if let Some((start, end)) = timed.presented {
            let done = panel.0.now_ms();
            keys.after_refresh(turn && reader.reading());
            seq += 1;
            println!(
                "X4 step before_ms={} after_ms={} total_ms={} seq={seq} turn={turn}",
                start.saturating_sub(now),
                done.saturating_sub(end),
                done.saturating_sub(now)
            );
            touch::after_refresh(&mut board.touch);
            report(
                &reader,
                match action {
                    Input::Reader(Event::Button(_)) => "button",
                    Input::Reader(Event::Touch(_)) => "touch",
                    Input::Reader(_) => "poll",
                    Input::Home => "home",
                    Input::Settings => "settings",
                    Input::Sleep => "sleep-blocked",
                },
            );
            crate::memory::checkpoint("daily-input");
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
