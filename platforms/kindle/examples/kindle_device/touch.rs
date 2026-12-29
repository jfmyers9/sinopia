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
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

const IDLE: Duration = Duration::from_secs(180);

pub(super) enum Message {
    Touch([u8; 16]),
    Power(Event),
    #[cfg(feature = "bookorbit")]
    Network,
}

pub(super) struct Input<'a> {
    queue: Receiver<io::Result<Message>>,
    listener: Option<super::power::Listener>,
    #[cfg(feature = "bookorbit")]
    notify: mpsc::SyncSender<io::Result<Message>>,
    #[cfg(feature = "bookorbit")]
    pending: bool,
    asleep: bool,
    last: Instant,
    refreshed: &'a Cell<Duration>,
    contact: Contact,
    profile: Profile,
}

impl<'a> Input<'a> {
    pub(super) fn open(
        mut input: File,
        profile: Profile,
        refreshed: &'a Cell<Duration>,
        direct: bool,
    ) -> io::Result<Self> {
        let (tx, queue) = mpsc::sync_channel(32);
        let listener = direct
            .then(|| super::power::listen(tx.clone()))
            .transpose()?;
        #[cfg(feature = "bookorbit")]
        let notify = tx.clone();
        // A blocked kernel read must not prevent an idle exit. This single
        // reader belongs to the process and ends with the foreground command.
        thread::Builder::new().spawn(move || {
            loop {
                let mut raw = [0; 16];
                let read = input.read_exact(&mut raw);
                let failed = read.is_err();
                if tx
                    .send(read.map(|()| {
                        // Deterministic interleaving for the host KMC fixture only.
                        #[cfg(not(all(target_os = "linux", target_arch = "arm")))]
                        if direct && raw[8..12] == [0x16, 0, 0, 0] {
                            return Message::Power(if raw[12] == 0 {
                                Event::Sleep
                            } else {
                                Event::Wake
                            });
                        }
                        Message::Touch(raw)
                    }))
                    .is_err()
                    || failed
                {
                    break;
                }
            }
        })?;
        Ok(Self {
            queue,
            #[cfg(feature = "bookorbit")]
            notify,
            #[cfg(feature = "bookorbit")]
            pending: false,
            listener,
            asleep: false,
            last: Instant::now(),
            refreshed,
            contact: Contact::default(),
            profile,
        })
    }

    #[cfg(feature = "bookorbit")]
    pub(super) fn notifier(&self) -> impl Fn() + Send + Sync + 'static + use<> {
        let tx = self.notify.clone();
        move || {
            let _ = tx.send(Ok(Message::Network));
        }
    }
    pub(super) fn receive(&mut self) -> io::Result<Option<Event>> {
        let mut requested = false;
        loop {
            #[cfg(feature = "bookorbit")]
            if !self.asleep && !requested && core::mem::take(&mut self.pending) {
                return Ok(Some(Event::Network));
            }
            let idle = if requested {
                Duration::from_secs(10)
            } else if self.listener.is_some() {
                Duration::from_secs(900)
            } else {
                IDLE
            };
            let remaining = if self.asleep {
                idle
            } else {
                idle.saturating_sub(self.last.elapsed())
            };
            match self.queue.recv_timeout(remaining) {
                Err(RecvTimeoutError::Timeout) if self.asleep => continue,
                Err(RecvTimeoutError::Timeout) if self.listener.is_some() && !requested => {
                    super::power::sleep()?;
                    requested = true;
                    self.last = Instant::now();
                }
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => return Err(Error::other("input stopped")),
                Ok(Err(e)) => return Err(e),
                #[cfg(feature = "bookorbit")]
                Ok(Ok(Message::Network)) => self.pending = true,
                Ok(Ok(Message::Power(event))) => {
                    self.asleep = event == Event::Sleep;
                    self.contact = Contact::default();
                    self.last = Instant::now();
                    return Ok(Some(event));
                }
                Ok(Ok(Message::Touch(raw))) => {
                    if !self.asleep
                        && !requested
                        && let Some(event) =
                            self.contact.feed(self.profile, self.refreshed.get(), raw)?
                    {
                        self.last = Instant::now();
                        return Ok(Some(event));
                    }
                }
            }
        }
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
