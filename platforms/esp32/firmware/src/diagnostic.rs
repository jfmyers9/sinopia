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
        panel_crc,
    },
};
use std::io;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Default)]
struct Panel {
    attempts: usize,
    reject: bool,
    portrait: u32,
    native: u32,
}

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.attempts += 1;
        // Complete the transfer, then emulate a missing acknowledgement.
        // panel_crc scans the rotated panel a row at a time.
        self.portrait = checksum(frame);
        self.native = panel_crc(frame);
        if self.reject {
            return Err(io::Error::other("virtual panel rejected transfer"));
        }
        Ok(())
    }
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
    let session = Session::open(None, &frame, checkpoint)?;
    let mut app = App::new(session, frame)?;
    let mut panel = Panel::default();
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
        panel.reject = stage == "reject";
        if let Some(event) = event {
            let result = app.step(&mut panel, event, &ShelfLabels::BUTTONS);
            if panel.reject {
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
        println!(
            "X4 stage={stage} attempts={} sleeping={} rejected={} chapter={} byte={} crc32={crc:08x} panel_crc32={:08x}",
            panel.attempts,
            app.sleeping(),
            panel.reject,
            shown.chapter.ok_or("not EPUB")?,
            shown.byte_offset,
            panel.native,
        );
        checkpoint(stage);
        // On rejection the scratch frame contains the attempted second page.
        let image = usize::from(panel.reject || chapter == 1);
        let pair = (crc, panel.native);
        if panel.attempts != attempts
            || app.sleeping() != sleeping
            || shown
                != (ReadingPosition {
                    chapter: Some(chapter),
                    byte_offset: 0,
                })
            || panel.portrait != crc
            || (crc == DESKTOP_CRC32) != (image == 0)
            || *pages[image].get_or_insert(pair) != pair
        {
            return Err("unexpected X4 transition".into());
        }
    }
    Ok(pages[0].ok_or("missing start frame")?.0)
}
