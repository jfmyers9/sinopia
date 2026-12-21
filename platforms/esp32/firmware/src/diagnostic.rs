//! The same virtual peripherals and replay run in a host test and on Xtensa.
use sinopia_core::{
    Display, Frame, Input, ReadingPosition,
    touch::{Direction, Gesture},
};
use sinopia_esp32::{
    DESKTOP_CRC32, checksum,
    sdcard::{Session, ShelfLabels},
    waveshare::Button,
    x4::{
        App, Event,
        input::{Contact, PageKeys},
        panel::{Driver, MAX_BUSY_POLLS, Transport},
    },
};
use std::io;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Default, PartialEq, Eq)]
enum Fault {
    #[default]
    None,
    Row,
    Timeout,
    Reject,
}

#[derive(Default)]
struct Panel {
    fault: Fault,
    attempts: usize,
    rows: usize,
    polls: usize,
    accepted: usize,
    aborted: usize,
}

impl Transport for Panel {
    fn begin(&mut self) -> io::Result<()> {
        self.attempts += 1;
        self.rows = 0;
        self.polls = 0;
        Ok(())
    }

    fn write_row(&mut self, index: usize, bytes: &[u8]) -> io::Result<()> {
        if index != self.rows || bytes.len() != 100 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if self.fault == Fault::Row && index == 240 {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.rows += 1;
        Ok(())
    }

    fn refresh(&mut self) -> io::Result<()> {
        if self.rows != 480 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(())
    }

    fn busy(&mut self) -> io::Result<bool> {
        self.polls += 1;
        Ok(self.fault == Fault::Timeout || self.polls == 1)
    }

    fn acknowledge(&mut self) -> io::Result<()> {
        if self.fault == Fault::Reject {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.accepted += 1;
        Ok(())
    }

    fn abort(&mut self) {
        // No pixels are retained. Leave the counters available for the trace.
        self.aborted += 1;
    }
}

// Exercise the same driver before starting the seven reader steps, using
// the existing frame and independent counters so no book event is emitted.
fn faults(frame: &Frame) -> Result<()> {
    for (stage, fault, kind, rows, polls) in [
        ("row", Fault::Row, io::ErrorKind::BrokenPipe, 240, 0),
        (
            "timeout",
            Fault::Timeout,
            io::ErrorKind::TimedOut,
            480,
            MAX_BUSY_POLLS,
        ),
    ] {
        let mut driver = Driver::new(Panel {
            fault,
            ..Panel::default()
        });
        let result = driver.present(frame);
        let bus = driver.transport();
        println!(
            "PANEL stage={stage} rows={} polls={} accepted={} aborted={}",
            bus.rows, bus.polls, bus.accepted, bus.aborted,
        );
        if result.err().map(|e| e.kind()) != Some(kind)
            || (bus.rows, bus.polls, bus.accepted, bus.aborted) != (rows, polls, 0, 1)
        {
            return Err("panel fault escaped abort".into());
        }
    }
    Ok(())
}

fn swipe() -> Result<Event> {
    // Ready, one contact, ID 1, (400,400) -> (80,400) -> release.
    let mut finger = Contact::default();
    if finger
        .report(&[0x81, 1, 144, 1, 144, 1, 1, 0, 0], 0)
        .is_some()
        || finger
            .report(&[0x81, 1, 80, 0, 144, 1, 1, 0, 0], 80)
            .is_some()
    {
        return Err("premature contact event".into());
    }
    match finger.report(&[0x80], 100) {
        Some(event @ Event::Touch(Gesture::Swipe(Direction::Left))) => Ok(event),
        _ => Err("swipe decode failed".into()),
    }
}

fn key(direction: Input) -> Result<Event> {
    let mut keys = PageKeys::default();
    let mut decoded = None;
    let right = direction == Input::Next;
    for (left_high, right_high) in [(true, true), (right, !right), (true, true)] {
        for _ in 0..4 {
            if let Some(event) = keys.sample(left_high, right_high)
                && decoded.replace(event).is_some()
            {
                return Err("duplicate page key".into());
            }
        }
    }
    match decoded {
        Some(event @ Event::Button(Button::Page(d))) if d == direction => Ok(event),
        _ => Err("page key decode failed".into()),
    }
}

pub fn replay(
    frame: Frame,
    checkpoint: fn(&str),
    inspect: impl FnOnce(&Frame) -> Result<()>,
) -> Result<u32> {
    faults(&frame)?;
    let session = Session::open(None, &frame, checkpoint)?;
    let mut app = App::new(session, frame)?;
    let mut panel = Driver::new(Panel::default());
    app.start(&mut panel)?;
    inspect(app.frame())?;

    let mut pages = [None; 2];
    // Input, cumulative transfers, retained sleep and acknowledged chapter.
    for (stage, event, attempts, sleeping, chapter) in [
        ("start", None, 1, false, 0),
        ("swipe", Some(swipe()?), 2, false, 1),
        ("sleep", Some(Event::Sleep), 2, true, 1),
        ("ignored", Some(key(Input::Next)?), 2, true, 1),
        ("wake", Some(Event::Wake), 3, false, 1),
        ("previous", Some(key(Input::Previous)?), 4, false, 0),
        ("reject", Some(key(Input::Next)?), 5, false, 0),
    ] {
        let reject = stage == "reject";
        if reject {
            panel.transport_mut().fault = Fault::Reject;
        }
        if let Some(event) = event {
            let result = app.step(&mut panel, event, &ShelfLabels::BUTTONS);
            if reject {
                if result.is_ok() {
                    return Err("expected failed presentation".into());
                }
            } else {
                result?;
            }
        }
        let shown = app
            .session()
            .displayed()
            .ok_or("missing displayed position")?;
        let crc = checksum(app.frame());
        let native = panel.transfer_crc().ok_or("incomplete panel transfer")?;
        let bus = panel.transport();
        println!(
            "X4 stage={stage} attempts={} sleeping={} rejected={} chapter={} byte={} crc32={crc:08x} panel_crc32={:08x}",
            bus.attempts,
            app.sleeping(),
            reject,
            shown.chapter.ok_or("not EPUB")?,
            shown.byte_offset,
            native,
        );
        checkpoint(stage);
        // On rejection the scratch frame contains the attempted second page.
        let image = usize::from(reject || chapter == 1);
        let pair = (crc, native);
        if bus.attempts != attempts
            || app.sleeping() != sleeping
            || shown
                != (ReadingPosition {
                    chapter: Some(chapter),
                    byte_offset: 0,
                })
            || bus.accepted != attempts - usize::from(reject)
            || bus.aborted != usize::from(reject)
            || bus.polls != 2
            || (crc == DESKTOP_CRC32) != (image == 0)
            || *pages[image].get_or_insert(pair) != pair
        {
            return Err("unexpected X4 transition".into());
        }
    }
    let bus = panel.transport();
    println!(
        "PANEL stage=reader rows={} polls={} accepted={} aborted={}",
        bus.rows, bus.polls, bus.accepted, bus.aborted,
    );
    Ok(pages[0].ok_or("missing start frame")?.0)
}
