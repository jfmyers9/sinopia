//! The host supplies the peripherals. Rendering, acknowledged navigation,
//! sleep, wake and SD persistence use the same App as the S3 diagnostic.
use super::{
    Device, Display, Frame, Key, SHELF, Session, ShelfReturn, button, framebuffer, sd_error,
};
use sinopia_core::touch::Gesture;
use sinopia_esp32::x4::daily::{Check, Outcome, Reviewer};
use sinopia_esp32::x4::{App, Event, input, panel};
use std::{io, sync::OnceLock};

static MOCK_SYNC: OnceLock<()> = OnceLock::new();

pub(crate) fn enable_mock_sync() {
    let _ = MOCK_SYNC.set(());
}

// Explicit offline simulator fixture. No transport, retained credentials,
// remote position or transfer capability.
struct Match;
impl Reviewer for Match {
    fn profile_device(&self) -> Option<[u8; 6]> {
        Some([2, 0, 0, 0, 0, 1])
    }
    fn begin(
        &mut self,
        check: Check,
        _: Box<sinopia_esp32::x4::connect::Form>,
        _: &std::path::Path,
        _: sinopia_core::ReadingPosition,
    ) -> Result<(), Outcome> {
        if check != Check::Progress {
            return Err(Outcome::Unavailable);
        }
        eprintln!("Mock KOReader progress check");
        Ok(())
    }
    fn poll(&mut self) -> Option<Outcome> {
        Some(Outcome::Same)
    }
    fn cancel(&mut self) {}
}

/// Virtual panel RAM belongs to the computer. Reconstruct the image from
/// the transferred bytes so an orientation or bit-order mistake is visible.
struct Panel<'a, D> {
    staged: Frame,
    display: &'a mut D,
    refreshing: bool,
}

impl<D: Display<Error = io::Error>> panel::Transport for Panel<'_, D> {
    fn begin(&mut self) -> io::Result<()> {
        self.staged.clear();
        Ok(())
    }

    fn write_row(&mut self, x: usize, scanline: &[u8]) -> io::Result<()> {
        for (y, row) in self.staged.rows_mut().enumerate() {
            let column = 799 - y;
            if scanline[column / 8] & (0x80 >> (column % 8)) == 0 {
                row[x / 8] &= !(0x80 >> (x % 8));
            }
        }
        Ok(())
    }

    fn refresh(&mut self) -> io::Result<()> {
        // One busy sample per transfer, independent of host scheduling.
        self.refreshing = true;
        Ok(())
    }

    fn busy(&mut self) -> io::Result<bool> {
        Ok(std::mem::take(&mut self.refreshing))
    }

    fn acknowledge(&mut self) -> io::Result<()> {
        self.display.present(&self.staged)
    }

    fn abort(&mut self) {
        self.refreshing = false;
        self.staged.clear();
    }
}

/// Feed the first and last native contact coordinates to the same decoder
/// as the S3. The window has already excluded cancelled and stale contacts.
pub(crate) fn contact(start: (u16, u16), end: (u16, u16), ms: u64) -> Option<Gesture> {
    match release(start, end, ms, false) {
        Some(Event::Touch(gesture)) => Some(gesture),
        _ => None,
    }
}

fn release(start: (u16, u16), end: (u16, u16), ms: u64, selecting: bool) -> Option<Event> {
    let mut contact = input::Contact::default();
    for (x, y) in [start, end] {
        let [xl, xh] = x.to_le_bytes();
        let [yl, yh] = y.to_le_bytes();
        contact.report(&[0x81, 0, xl, xh, yl, yh, 1, 0, 0], 0);
    }
    contact.report_mode(&[0x80], ms, selecting)
}

/// A host page click represents a complete, debounced press and release.
fn page_key(next: bool) -> Option<Event> {
    let mut keys = input::PageKeys::default();
    let idle = [(true, true); 4];
    idle.into_iter()
        .chain([(next, !next); 10])
        .chain(idle)
        .find_map(|(left, right)| keys.sample(left, right))
}

pub(super) fn read<D: Display<Error = io::Error>>(
    session: Session<'_>,
    frame: Frame,
    display: &mut D,
    mut keys: impl Iterator<Item = Key>,
    mut on_shelf: Option<ShelfReturn<'_, D>>,
) -> io::Result<()> {
    let mut panel = panel::Driver::new(Panel {
        staged: framebuffer(Device::X4Pro)?,
        display,
        refreshing: false,
    });
    let mut app = App::new(session, frame).map_err(sd_error)?;
    app.start(&mut panel).map_err(sd_error)?;
    while let Some(key) = keys.next() {
        let event = match key {
            Key::Sleep => Some(Event::Sleep),
            Key::Wake => Some(Event::Wake),
            Key::Touch(g) => input::gesture(g),
            Key::Up | Key::Left => page_key(false),
            Key::Down | Key::Right => page_key(true),
            _ => Some(input::button(button(key))),
        };
        let Some(event) = event else { continue };
        app.step(&mut panel, event, &SHELF).map_err(sd_error)?;
        if app.sleeping() {
            continue;
        }
        while app.session().tools().loading() {
            app.step(&mut panel, Event::Poll, &SHELF)
                .map_err(sd_error)?;
        }
        if app.session().library_open()
            && let Some(finish) = on_shelf.take()
        {
            if !finish(panel.transport_mut().display, &mut keys)? {
                break;
            }
            panel.present(app.frame())?;
        }
    }
    Ok(())
}

/// Mirror the device's unmarked-card startup and deep sleep. No live
/// light, battery or network is attached to this host.
pub(crate) fn daily(
    root: &std::path::Path,
    display: &mut impl Display<Error = io::Error>,
    keys: impl Iterator<Item = Key>,
) -> io::Result<()> {
    use sinopia_esp32::x4::daily::{Host, Input, Reader};
    struct Virtual(Option<Match>);
    impl Host for Virtual {
        fn reviewer(&mut self) -> Option<&mut dyn Reviewer> {
            self.0.as_mut().map(|m| m as &mut dyn Reviewer)
        }
        fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
            Ok(())
        }
        fn battery(&mut self) -> Option<(u8, bool)> {
            None
        }
    }
    let mut panel = panel::Driver::new(Panel {
        staged: framebuffer(Device::X4Daily)?,
        display,
        refreshing: false,
    });
    let mut host = Virtual(MOCK_SYNC.get().map(|_| Match));
    let boot = |host: &mut Virtual, panel: &mut panel::Driver<_>| -> io::Result<_> {
        let mut reader = Reader::open(root, host).map_err(sd_error)?;
        reader.start(panel).map_err(sd_error)?;
        Ok(reader)
    };
    let mut awake = Some(boot(&mut host, &mut panel)?);
    for key in keys {
        let Some(reader) = &mut awake else {
            if matches!(key, Key::Wake | Key::Power) {
                awake = Some(boot(&mut host, &mut panel)?);
            }
            continue;
        };
        let action = match key {
            Key::Idle => {
                reader.idle_chapter();
                continue;
            }
            Key::Wake => continue,
            Key::Home | Key::HoldHome => {
                let mut pad = input::Contact::default();
                pad.report(&[0x90], 0);
                let ms = if key == Key::HoldHome {
                    input::HOME_HOLD_MS
                } else {
                    100
                };
                let Some(event) = pad.report(&[0x80], ms) else {
                    continue;
                };
                Input::from_touch(event)
            }
            Key::Power | Key::Sleep => Input::Sleep,
            Key::Menu => Input::Settings,
            Key::Touch(g) => Input::Reader(Event::Touch(g)),
            Key::Drag(start, end) => {
                let Some(event) = release(start, end, 0, reader.selecting()) else {
                    continue;
                };
                Input::from_touch(event)
            }
            Key::Connect | Key::Text(_) | Key::Erase => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "x4-daily is offline",
                ));
            }
            other => Input::Reader(Event::Button(button(other))),
        };
        if reader
            .step(&mut panel, action, &mut host)
            .map_err(sd_error)?
        {
            let screen = awake.take().unwrap().into_sleep_screen(&host);
            panel.present(&screen)?;
            continue;
        }
        while reader.loading() {
            if host.0.is_some() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            reader
                .step(&mut panel, Input::Reader(Event::Poll), &mut host)
                .map_err(sd_error)?;
        }
    }
    Ok(())
}
