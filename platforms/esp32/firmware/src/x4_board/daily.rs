//! Physical peripherals for the shared offline reader. Own each handle on
//! one task and drop the reader before unmounting or arming EXT1.
use super::{power, touch};
use sinopia_esp32::x4::daily::Host;
use std::io;

pub(super) struct Board {
    lamp: Option<power::Light>,
    touch: Option<touch::Touch>,
}

impl Board {
    pub(super) fn open() -> Self {
        Self {
            lamp: power::Light::open().ok(),
            touch: touch::Touch::open().ok(),
        }
    }
}

impl Host for Board {
    fn light(&mut self, brightness: u8, warmth: u8) -> io::Result<()> {
        self.lamp
            .as_mut()
            .ok_or(io::ErrorKind::NotConnected)?
            .set(brightness, warmth)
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
use super::{Bus, Panel, card::Card, idle, pins::Pins};
#[cfg(not(test))]
use sinopia_core::{Display, Frame};
#[cfg(not(test))]
use sinopia_esp32::{
    waveshare::Buttons,
    x4::{
        Event, UI_FONT,
        daily::{Input, Reader, sleep_screen},
        input::PageKeys,
    },
};

#[cfg(not(test))]
struct Timed<'a> {
    panel: &'a mut Panel<Pins>,
    presented: Option<(u64, u64)>,
}

#[cfg(not(test))]
impl Display for Timed<'_> {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        let start = self.panel.0.now_ms();
        self.panel.present(frame)?;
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
    let mut keys = PageKeys::default();
    reader.start(panel)?;
    touch::after_refresh(&mut board.touch);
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
    let mut timer = idle::Idle::new(panel.0.now_ms());
    loop {
        std::thread::sleep(std::time::Duration::from_millis(Buttons::POLL_MS));
        let (left, right) = panel.0.levels();
        let high = panel.0.power_high();
        let now = panel.0.now_ms();
        let key = if high {
            keys.sample(left, right)
        } else {
            keys = PageKeys::default();
            None
        };
        let gesture = touch::sample(&mut board.touch, !high || !left || !right || key.is_some());
        let input = key.or(gesture);
        if input.is_some() || !left || !right {
            timer.activity(now);
        }
        let action = match timer.sample(now, high) {
            Some(idle::Action::Sleep) => Input::Sleep,
            Some(idle::Action::Settings) => Input::Settings,
            None if input.is_none() && reader.loading() => Input::Reader(Event::Poll),
            None => match input {
                Some(event) => Input::Reader(event),
                None => continue,
            },
        };
        let mut timed = Timed {
            panel,
            presented: None,
        };
        if reader.step(&mut timed, action, board)? {
            return Ok(());
        }
        if let Some((start, end)) = timed.presented {
            let done = panel.0.now_ms();
            println!(
                "X4 step before_ms={} after_ms={} total_ms={}",
                start.saturating_sub(now),
                done.saturating_sub(end),
                done.saturating_sub(now)
            );
            touch::after_refresh(&mut board.touch);
            keys = PageKeys::default();
            timer.activity(done);
            report(
                &reader,
                match action {
                    Input::Reader(Event::Button(_)) => "button",
                    Input::Reader(Event::Touch(_)) => "touch",
                    Input::Reader(_) => "poll",
                    Input::Settings => "power",
                    Input::Sleep => "sleep-blocked",
                },
            );
            crate::memory::checkpoint("daily-input");
        }
    }
}

#[cfg(not(test))]
pub(super) fn run() -> crate::Result<()> {
    println!("X4 power_wake={}", power::woke_by_power());
    let mut panel = Panel::open(Pins::open()?, true)?.ok_or("X4 display unavailable")?;
    // Switch only after both GPIO ID reads, never for an unknown panel.
    panel.0.enable_spi()?;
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
