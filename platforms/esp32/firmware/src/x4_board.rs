//! Physical X4 Pro. Only the QY UC8179 signature documented by FreeInk
//! 564922d is supported. See the board notes for hardware references.
use sinopia_core::{Display, Frame, PixelFormat};
use sinopia_esp32::x4::panel::scan_qy_bands;
#[cfg(any(test, not(any(feature = "x4-inspect", feature = "x4-offline"))))]
use sinopia_esp32::{
    waveshare::Button,
    x4::{Event, input::PageKeys},
};
use std::io;

#[cfg(any(feature = "x4-inspect", feature = "x4-offline"))]
#[allow(unsafe_code)]
mod card;
#[cfg(feature = "x4-connected")]
mod clock;
#[cfg(feature = "x4-daily")]
mod daily;
#[cfg(feature = "x4-daily")]
mod differential;
#[cfg(feature = "x4-daily")]
mod idle;
#[cfg(feature = "x4-connected")]
mod network;
#[cfg(not(test))]
#[allow(unsafe_code)]
mod pins;
#[cfg(feature = "x4-daily")]
#[allow(unsafe_code)]
mod power;
#[cfg(feature = "x4-bench-lut")]
mod reader_lut;
#[cfg(all(not(test), feature = "x4-daily"))]
pub(super) use power::start_board;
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
    fn write_band(&mut self, rows: &[[u8; 100]; 8]) -> io::Result<()> {
        for row in rows {
            self.write(true, row)?;
        }
        Ok(())
    }
    fn drain_bands(&mut self) -> io::Result<()> {
        Ok(())
    }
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

// Only ordinary page turns carry work. A keyboard edit can be partial
// but must never select the reader-specific comparison waveform.
struct PageTurn<'a> {
    prepare: &'a mut dyn FnMut(),
}

struct Panel<B>(B, #[cfg(feature = "x4-daily")] differential::History);

#[derive(Default)]
struct Phases {
    power_on: u64,
    waveform: u64,
    stage: u64,
}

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
        let mut panel = Self(
            bus,
            #[cfg(feature = "x4-daily")]
            differential::History::default(),
        );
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
        self.wait_since(self.0.now_ms(), busy, limit_ms, stage)
    }

    fn wait_since(&mut self, start: u64, busy: bool, limit_ms: u32, stage: &str) -> io::Result<()> {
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
        #[cfg(feature = "x4-daily")]
        if on && self.1.enabled() {
            self.1.power_pending = true;
        }
        self.0.command(if on { 0x04 } else { 0x02 }, &[])?;
        self.0.delay(10);
        self.wait(false, 30_000, if on { "power on" } else { "power off" })?;
        #[cfg(feature = "x4-daily")]
        if !on {
            self.1.power_pending = false;
        }
        Ok(())
    }

    fn plane(&mut self, command: u8, frame: &Frame) -> io::Result<()> {
        self.0.command(command, &[])?;
        scan_qy_bands(frame, |_, rows| self.0.write_band(rows))?;
        self.white_rows(120)
    }

    fn white_rows(&mut self, count: usize) -> io::Result<()> {
        const WHITE: [[u8; 100]; 8] = [[0xff; 100]; 8];
        debug_assert!(count.is_multiple_of(8));
        for _ in 0..count / 8 {
            self.0.write_band(&WHITE)?;
        }
        self.0.drain_bands()
    }

    fn refresh(
        &mut self,
        partial: bool,
        prepare: Option<&mut dyn FnMut()>,
        phases: &mut Phases,
    ) -> io::Result<()> {
        let start = self.0.now_ms();
        self.power(true)?;
        phases.power_on = self.0.now_ms().saturating_sub(start);
        // Keep the existing QY S3 VCOM setting for both OTP waveforms.
        self.0.command(0x82, &[0x14])?;
        if partial {
            #[cfg(feature = "x4-daily")]
            {
                self.1.partial_pending = true;
            }
            self.0.command(0x91, &[])?;
        }
        let start = self.0.now_ms();
        let trigger = self.0.command(0x12, &[]);
        // A failed acknowledgement may still have started a waveform.
        // Preserve the completion wait but never stage on a trigger error.
        #[cfg(feature = "x4-daily")]
        if self.1.enabled() && trigger.is_err() {
            return trigger.and(self.waveform(None, phases));
        }
        trigger?;
        self.waveform(prepare, phases)?;
        phases.waveform = self.0.now_ms().saturating_sub(start);
        Ok(())
    }

    fn waveform(
        &mut self,
        prepare: Option<&mut dyn FnMut()>,
        phases: &mut Phases,
    ) -> io::Result<()> {
        self.wait(true, 50, "refresh assertion")?;
        let start = self.0.now_ms();
        if let Some(work) = prepare {
            work();
            phases.stage = self.0.now_ms().saturating_sub(start);
        }
        // Staging is part of the same deadline. Never issue panel commands
        // or count the page until BUSY has actually cleared.
        self.wait_since(start, false, 30_000, "refresh completion")
    }

    fn draw(&mut self, frame: &Frame, partial: bool, turn: Option<PageTurn<'_>>) -> io::Result<()> {
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        #[cfg(feature = "x4-daily")]
        let start = self.0.now_ms();
        self.wait(false, 100, "before write")?;
        #[cfg(feature = "x4-daily")]
        self.recover()?;

        // DTM2 is always the complete new image. Only a seeded partial
        // can use the retained DTM1 instead of clearing it to white.
        self.plane(0x13, frame)?;
        if !partial {
            self.0.command(0x10, &[])?;
            self.white_rows(600)?;
        }
        self.0.command(0x50, &[0x29, 0x07])?;
        self.0.command(0xe0, &[0x02])?;
        self.0.command(0xe5, &[if partial { 0x5a } else { 0x1e }])?;
        let experiment = cfg!(feature = "x4-bench-lut") && partial && turn.is_some();
        self.0
            .command(0x00, &[if experiment { 0x3f } else { 0x1f }, 0x48])?;
        if partial {
            // UC8179 S3 whole-panel differential. No window.
            self.0.command(0x03, &[0])?;
            self.0.command(0xe1, &[0x02])?;
            #[cfg(feature = "x4-bench-lut")]
            if experiment {
                reader_lut::load(&mut self.0)?;
            }
        }

        #[cfg(feature = "x4-daily")]
        let transferred = self.0.now_ms();
        let mut phases = Phases::default();
        let result = self.refresh(partial, turn.map(|t| t.prepare), &mut phases);
        // Never interrupt a waveform. On any idle error, attempt
        // cleanup but preserve the first failure for the reader.
        if self.0.busy() {
            println!("X4 still BUSY, power-off unconfirmed");
            return result.and(Err(io::ErrorKind::TimedOut.into()));
        }
        #[cfg(feature = "x4-daily")]
        let result = result.and(self.exit_partial());
        #[cfg(feature = "x4-daily")]
        let sync_start = self.0.now_ms();
        let result = result.and_then(|()| {
            self.0.command(0x50, &[0xa9, 0x07])?;
            #[cfg(feature = "x4-daily")]
            if self.1.enabled() {
                self.plane(0x10, frame)?;
            }
            Ok(())
        });
        if self.0.busy() {
            return result.and(Err(io::ErrorKind::TimedOut.into()));
        }
        #[cfg(feature = "x4-daily")]
        let off_start = self.0.now_ms();
        #[cfg(feature = "x4-daily")]
        let sync_ms = off_start.saturating_sub(sync_start);
        result.and(self.power(false))?;
        #[cfg(feature = "x4-daily")]
        {
            let end = self.0.now_ms();
            let total = end.saturating_sub(start);
            println!(
                "X4 phases on_ms={} wave_ms={} stage_ms={} off_ms={}",
                phases.power_on,
                phases.waveform,
                phases.stage,
                end.saturating_sub(off_start)
            );
            let transfer = transferred.saturating_sub(start) + sync_ms;
            println!(
                "X4 refresh ms={total} transfer_ms={transfer} panel_ms={} partial={partial} sync_ms={sync_ms}",
                total.saturating_sub(transfer)
            );
        }
        Ok(())
    }
}

impl<B: Bus> Display for Panel<B> {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        #[cfg(feature = "x4-daily")]
        return self.update(frame, false);
        #[cfg(not(feature = "x4-daily"))]
        self.draw(frame, false, None)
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
    let mut boot = true;
    loop {
        daily::run(boot)?;
        // A rejected sleep reopens the card without another CPU reset.
        boot = false;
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
