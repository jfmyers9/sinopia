//! ARM32 little-endian evdev, type B multi-touch in portrait pixels.
use sinopia_core::{
    controls::Command,
    touch::{self, Direction, Gesture},
};
use sinopia_kindle::{Event, Profile};
use std::{
    cell::Cell,
    fs::File,
    io::{self, Error, Read},
    path::Path,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

const IDLE: Duration = Duration::from_secs(180);

pub(super) struct Input<'a> {
    queue: Receiver<io::Result<[u8; 16]>>,
    refreshed: &'a Cell<Duration>,
    contact: Contact,
    profile: Profile,
}

impl<'a> Input<'a> {
    pub(super) fn open(
        path: &Path,
        profile: Profile,
        refreshed: &'a Cell<Duration>,
    ) -> io::Result<Self> {
        let mut input = File::open(path)?;
        let (tx, queue) = mpsc::sync_channel(32);
        // A blocked kernel read must not prevent an idle exit. This single
        // reader belongs to the process and ends with the foreground command.
        thread::Builder::new().spawn(move || {
            loop {
                let mut raw = [0; 16];
                let read = input.read_exact(&mut raw);
                let failed = read.is_err();
                if tx.send(read.map(|()| raw)).is_err() || failed {
                    break;
                }
            }
        })?;
        Ok(Self {
            queue,
            refreshed,
            contact: Contact::default(),
            profile,
        })
    }

    pub(super) fn receive(&mut self) -> io::Result<Option<Event>> {
        let start = Instant::now();
        while let Some(remaining) = IDLE.checked_sub(start.elapsed()) {
            let raw = match self.queue.recv_timeout(remaining) {
                Ok(raw) => raw?,
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(Error::other("touch input stopped"));
                }
            };
            if let Some(event) = self.contact.feed(self.profile, self.refreshed.get(), raw)? {
                return Ok(Some(event));
            }
        }
        Ok(None)
    }
}

#[derive(Default)]
struct Contact {
    slot: u32,
    active: u32,
    // evdev omits unchanged coordinates, even across lifts.
    x: Option<u16>,
    y: Option<u16>,
    down: Option<Duration>,
    start: Option<(u16, u16)>,
    cancelled: bool,
}

impl Contact {
    fn feed(
        &mut self,
        profile: Profile,
        refreshed: Duration,
        raw: [u8; 16],
    ) -> io::Result<Option<Event>> {
        let sec = u32::from_le_bytes(raw[..4].try_into().unwrap());
        let usec = u32::from_le_bytes(raw[4..8].try_into().unwrap());
        let time = Duration::from_secs(sec.into()) + Duration::from_micros(usec.into());
        let kind = u16::from_le_bytes(raw[8..10].try_into().unwrap());
        let code = u16::from_le_bytes(raw[10..12].try_into().unwrap());
        let value = i32::from_le_bytes(raw[12..].try_into().unwrap());
        match (kind, code) {
            (0, 3) => return Err(Error::other("evdev lost events, reopen the reader")),
            (3, 0x2f) => {
                // ABS_MT_SLOT
                if !(0..32).contains(&value) {
                    return Err(Error::other("unsupported touch slot"));
                }
                self.slot = value as u32;
            }
            (3, 0x39) if value >= 0 => {
                // ABS_MT_TRACKING_ID
                self.cancelled |=
                    self.active != 0 || self.slot != 0 || self.down.is_some() || time <= refreshed;
                self.active |= 1 << self.slot;
                self.down = Some(time);
            }
            (3, 0x39) => self.active &= !(1 << self.slot),
            (3, 0x35) if self.slot == 0 => self.x = u16::try_from(value).ok(),
            (3, 0x36) if self.slot == 0 => self.y = u16::try_from(value).ok(),
            (0, 0) => return Ok(self.report(profile, time)), // SYN_REPORT
            _ => {}
        }
        Ok(None)
    }

    fn report(&mut self, profile: Profile, time: Duration) -> Option<Event> {
        let point = self
            .x
            .zip(self.y)
            .filter(|&(x, y)| x < profile.width && y < profile.height);
        if self.active != 0 {
            self.cancelled |= point.is_none();
            self.start = self.start.or(point);
            return None;
        }
        let start = self.start.take();
        let down = self.down.take();
        if std::mem::take(&mut self.cancelled) {
            return None;
        }
        let elapsed = time.checked_sub(down?)?.as_millis();
        let start = start?;
        let gesture = touch::classify(
            profile.width.into(),
            profile.height.into(),
            start,
            point?,
            elapsed as u64,
        )?;
        Some(
            if gesture == Gesture::Swipe(Direction::Down) && start.1 < profile.height / 10 {
                Event::Command(Command::Back)
            } else {
                Event::Touch(gesture)
            },
        )
    }
}
