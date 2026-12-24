//! Physical X4 Pro. Only the QY UC8179 signature documented by FreeInk
//! 564922d is supported. See the board notes for hardware references.
use sinopia_core::{Display, Frame, PixelFormat};
use sinopia_esp32::x4::panel::scan_qy;
#[cfg(any(test, not(any(feature = "x4-inspect", feature = "x4-offline"))))]
use sinopia_esp32::{
    waveshare::Button,
    x4::{Event, input::PageKeys},
};
use std::io;

#[cfg(any(feature = "x4-inspect", feature = "x4-offline"))]
#[allow(unsafe_code)]
mod card;
#[cfg(feature = "x4-daily")]
mod daily;
#[cfg(feature = "x4-daily")]
mod idle;
#[cfg(not(test))]
#[allow(unsafe_code)]
mod pins;
#[cfg(feature = "x4-daily")]
#[allow(unsafe_code)]
mod power;
#[cfg(all(test, feature = "x4-daily"))]
#[path = "x4_board/pins/transfer.rs"]
mod spi_transfer;
#[cfg(test)]
mod tests;
#[cfg(feature = "x4-touch")]
#[allow(unsafe_code)]
mod touch;

trait Bus {
    fn reset(&mut self, high_ms: u32, low_ms: u32, settle_ms: u32) -> io::Result<()>;
    fn read(&mut self, command: u8, bytes: &mut [u8]) -> io::Result<()>;
    fn write(&mut self, data: bool, bytes: &[u8]) -> io::Result<()>;
    fn busy(&self) -> bool;
    fn delay(&mut self, ms: u32);
    fn now_ms(&self) -> u64;

    fn command(&mut self, op: u8, args: &[u8]) -> io::Result<()> {
        self.write(false, &[op])?;
        if !args.is_empty() {
            self.write(true, args)?;
        }
        Ok(())
    }
}

struct Panel<B>(B);

impl<B: Bus> Panel<B> {
    fn open(mut bus: B, enable_profile: bool) -> io::Result<Option<Self>> {
        // No assumption about BUSY polarity until identification. Do not
        // accept a floating bus, ID-only match or an unreadable second pass.
        for pulse in [1, 50] {
            bus.reset(2, pulse, 30)?;
            let mut flag = [0];
            let mut version = [0; 5];
            bus.read(0x71, &mut flag)?;
            bus.read(0x70, &mut version)?;
            println!("X4 probe FLG={:02x} VER={version:02x?}", flag[0]);
            if flag != [0x13] || version != [0, 0, 1, 0xff, 0xff] {
                return Err(io::Error::other("unconfirmed X4 Pro panel"));
            }
            bus.delay(2);
        }
        if !enable_profile {
            return Ok(None);
        }
        bus.reset(10, 10, 60)?;
        let mut panel = Self(bus);
        panel.wait(false, 100, "reset")?;
        // FreeInk UC8179 S3 profile: 600 addressed gates, 480 visible.
        panel.0.command(0x00, &[0x3f, 0x48])?;
        panel.0.command(0x61, &[0x03, 0x20, 0x02, 0x58])?;
        panel.0.command(0x65, &[0; 4])?;
        panel.0.command(0x03, &[0])?;
        panel.0.command(0x30, &[0x06])?;
        panel.0.command(0x06, &[0x25, 0x25, 0x3c, 0x25])?;
        panel.0.command(0xe1, &[0x02])?;
        panel.0.command(0xe3, &[0x22])?;
        Ok(Some(panel))
    }

    fn wait(&mut self, busy: bool, limit_ms: u32, stage: &str) -> io::Result<()> {
        let start = self.0.now_ms();
        let interval = if busy { 1 } else { 10 };
        // Also bound iterations if the host's timer stalls.
        for _ in 0..=limit_ms / interval {
            let elapsed = self.0.now_ms().saturating_sub(start);
            if elapsed > u64::from(limit_ms) {
                break;
            }
            if self.0.busy() == busy {
                return Ok(());
            }
            if elapsed >= u64::from(limit_ms) {
                break;
            }
            self.0.delay(interval);
        }
        println!("X4 BUSY timeout at {stage}, limit_ms={limit_ms}");
        Err(io::ErrorKind::TimedOut.into())
    }

    fn power(&mut self, on: bool) -> io::Result<()> {
        self.0.command(if on { 0x04 } else { 0x02 }, &[])?;
        self.0.delay(10);
        self.wait(false, 30_000, if on { "power on" } else { "power off" })
    }

    fn refresh(&mut self) -> io::Result<()> {
        self.power(true)?;
        // Only the S3 stock 26120701 profile. Never derive a drive
        // value from user data, or write an external waveform table.
        self.0.command(0x82, &[0x14])?;
        self.0.command(0x12, &[])?;
        self.wait(true, 50, "refresh assertion")?;
        self.wait(false, 30_000, "refresh completion")?;
        self.0.command(0x50, &[0xa9, 0x07])
    }
}

impl<B: Bus> Display for Panel<B> {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        #[cfg(feature = "x4-daily")]
        let start = self.0.now_ms();
        self.wait(false, 100, "before write")?;
        // Full refresh only. DTM2 uses portrait columns, followed by 120 white
        // padding rows. DTM1 is all white, even on subsequent page turns.
        self.0.command(0x13, &[])?;
        scan_qy(frame, |_, bytes| self.0.write(true, bytes))?;
        const WHITE: [u8; 100] = [0xff; 100];
        for _ in 480..600 {
            self.0.write(true, &WHITE)?;
        }
        self.0.command(0x10, &[])?;
        for _ in 0..600 {
            self.0.write(true, &WHITE)?;
        }
        self.0.command(0x50, &[0x29, 0x07])?;
        self.0.command(0xe0, &[0x02])?;
        self.0.command(0xe5, &[0x1e])?;
        self.0.command(0x00, &[0x1f, 0x48])?; // factory B/W waveform

        // Never interrupt an active waveform with a command. On an idle
        // error, try power-off once but keep the original failure.
        #[cfg(feature = "x4-daily")]
        let transferred = self.0.now_ms();
        let result = self.refresh();
        if self.0.busy() {
            println!("X4 still BUSY, power-off unconfirmed");
            return result.and(Err(io::ErrorKind::TimedOut.into()));
        }
        result.and(self.power(false))?;
        #[cfg(feature = "x4-daily")]
        {
            let end = self.0.now_ms();
            println!(
                "X4 refresh ms={} transfer_ms={} panel_ms={}",
                end.saturating_sub(start),
                transferred.saturating_sub(start),
                end.saturating_sub(transferred)
            );
        }
        Ok(())
    }
}

// Keep the original bundled-book display trial limited to page turns.
#[cfg(any(test, not(any(feature = "x4-inspect", feature = "x4-offline"))))]
fn page_key(keys: &mut PageKeys, left: bool, right: bool) -> Option<Event> {
    keys.sample(left, right)
        .filter(|event| matches!(event, Event::Button(Button::Page(_))))
}

#[cfg(all(not(test), not(any(feature = "x4-inspect", feature = "x4-offline"))))]
pub(super) fn run() -> crate::Result<()> {
    use crate::memory;
    use sinopia_esp32::{
        sdcard::{Session, ShelfLabels},
        waveshare::Buttons,
        x4::App,
    };

    let Some(mut panel) = Panel::open(pins::Pins::open()?, cfg!(feature = "x4-uc8179"))? else {
        println!("X4 probe PASS QY UC8179, display drive disabled");
        return Ok(());
    };
    let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000)?;
    if !memory::in_psram(frame.pixels()) {
        return Err("X4 frame outside PSRAM".into());
    }
    let session = Session::open(None, &frame, memory::checkpoint)?;
    let mut app = App::new(session, frame)?;
    panel.0.enable_keys()?;
    app.start(&mut panel)?;
    memory::checkpoint("presented");
    println!("X4 QY UC8179 ready, left=previous right=next");
    let mut keys = PageKeys::default();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(Buttons::POLL_MS));
        let (left, right) = panel.0.levels();
        if let Some(event) = page_key(&mut keys, left, right) {
            app.step(&mut panel, event, &ShelfLabels::BUTTONS)?;
            println!("X4 displayed {:?}", app.session().displayed());
        }
    }
}

#[cfg(all(not(test), any(feature = "x4-inspect", feature = "x4-offline")))]
pub(super) fn run() -> crate::Result<()> {
    // Cold chapter restore can exhaust app_main. Use the same stack budget
    // as the persistent QEMU replay. IDF handles stay on this one task.
    std::thread::Builder::new()
        .stack_size(48 * 1024)
        .spawn(|| mounted().map_err(|e| e.to_string()))?
        .join()
        .map_err(|_| "X4 SD task panicked")?
        .map_err(Into::into)
}

#[cfg(all(not(test), feature = "x4-inspect"))]
fn mounted() -> crate::Result<()> {
    // Probe only. Do not initialize the display or enter a writable session.
    Panel::open(pins::Pins::open()?, false)?;
    let card = card::Card::mount()?;
    let books = sinopia_esp32::sdcard::inspect_books(card.root())?;
    crate::memory::checkpoint("inspected");
    println!("X4 inspection PASS books={books}");
    Ok(())
}

#[cfg(all(not(test), feature = "x4-daily"))]
fn mounted() -> crate::Result<()> {
    loop {
        daily::run()?;
        // A press during shutdown cancels sleep. Reopen the card from
        // scratch, just as on wake, after all handles have been released.
        if let Err(error) = power::deep_sleep() {
            println!("X4 sleep cancelled: {error}");
        }
    }
}

#[cfg(all(not(test), feature = "x4-offline", not(feature = "x4-daily")))]
fn mounted() -> crate::Result<()> {
    use crate::{memory, offline};
    use sinopia_esp32::{
        waveshare::Buttons,
        x4::{Event, SHELF_LABELS},
    };
    let mut panel = Panel::open(pins::Pins::open()?, true)?.ok_or("X4 display unavailable")?;
    let card = card::Card::mount()?;
    let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000)?;
    if !memory::in_psram(frame.pixels()) {
        return Err("X4 frame outside PSRAM".into());
    }
    let mut app = offline::open(card.root(), frame)?;
    panel.0.enable_keys()?;
    let mut controls = offline::Controls::default();
    #[cfg(feature = "x4-touch")]
    let mut touch = touch::Touch::open()
        .inspect_err(|e| println!("X4 touch unavailable, using keys: {e}"))
        .ok();
    app.start(&mut panel)?;
    memory::checkpoint("offline-ready");
    println!("X4 offline ready");
    loop {
        std::thread::sleep(std::time::Duration::from_millis(Buttons::POLL_MS));
        let (left, right) = panel.0.levels();
        let power = panel.0.power_high();
        let key = controls.sample((left, right, power), app.sleeping());
        #[cfg(feature = "x4-touch")]
        let key = {
            let suppress = app.sleeping() || !left || !right || !power || key.is_some();
            key.or(touch::sample(&mut touch, suppress))
        };
        let event = key.or_else(|| {
            (!app.sleeping() && app.session().tools().loading()).then_some(Event::Poll)
        });
        if let Some(event) = event {
            app.step(&mut panel, event, &SHELF_LABELS)?;
            if event != Event::Poll {
                memory::checkpoint(if app.sleeping() {
                    "paused"
                } else {
                    "presented"
                });
            }
        }
    }
}
