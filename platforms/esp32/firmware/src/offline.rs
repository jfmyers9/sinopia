//! Shared by the two-boot replay and the physical X4 test-card builds.
//! A missing or malformed marker must stop before App opens any reader state.
use sinopia_core::Frame;
use sinopia_esp32::x4::{App, Event, input::PageKeys};
use std::{fs::File, io::Read, path::Path};

const MARKER: &[u8] = b"sinopia-x4-test\n";

pub(crate) fn open(root: &Path, frame: Frame) -> Result<App<'_>, Box<dyn std::error::Error>> {
    let mut file = File::open(root.join("SINOPIA.TST"))?;
    let mut bytes = [0; MARKER.len()];
    file.read_exact(&mut bytes)?;
    if bytes != MARKER || file.read(&mut [0])? != 0 {
        return Err("expected an X4 test card".into());
    }
    drop(file);
    App::open(root, frame)
}

/// All three contacts are active low. Arm only after a stable release.
/// Power toggles a retained session. It never powers down the SD bus.
#[derive(Default)]
pub(crate) struct Controls {
    pages: PageKeys,
    up: u8,
    down: u8,
    armed: bool,
}

impl Controls {
    pub(crate) fn sample(
        &mut self,
        (left, right, power): (bool, bool, bool),
        sleeping: bool,
    ) -> Option<Event> {
        if !power {
            self.pages = PageKeys::default();
            self.up = 0;
            self.down = self.down.saturating_add(1);
            if self.armed && self.down == 4 {
                self.armed = false;
                return Some(if sleeping { Event::Wake } else { Event::Sleep });
            }
            return None;
        }
        self.down = 0;
        self.up = self.up.saturating_add(1);
        if self.up >= 4 {
            self.armed = true;
        }
        if sleeping {
            return None;
        }
        self.pages.sample(left, right)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::PixelFormat;
    use sinopia_esp32::waveshare::Button;
    use std::fs;

    #[test]
    fn unmarked_or_invalid_card_never_starts_a_session() {
        let root = std::env::temp_dir().join(format!("sinopia-guard-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let marker = root.join("SINOPIA.TST");
        for contents in [
            None,
            Some(b"" as &[u8]),
            Some(b"sinopia-x4-test\nextra"),
            Some(b"sinopia-x4-fake\n"),
        ] {
            if let Some(bytes) = contents {
                fs::write(&marker, bytes).unwrap();
            }
            let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
            assert!(open(&root, frame).is_err());
            assert_eq!(
                fs::read_dir(&root).unwrap().count(),
                usize::from(contents.is_some())
            );
        }
        fs::remove_file(marker).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn boot_hold_bounce_and_sleep_discard_page_input() {
        let mut keys = Controls::default();
        let mut sleeping = false;
        let mut events = Vec::new();
        let idle = (true, true, true);
        let power = (true, true, false);
        let next = (true, false, true);
        for (pins, samples) in [
            (power, 90),
            (idle, 4),
            (power, 2),
            (idle, 4),
            (next, 8),
            (power, 90),
            (idle, 4),
            (next, 90),
            (idle, 4),
            (power, 4),
            (next, 90),
            (idle, 4),
            (next, 90),
            (idle, 4),
        ] {
            for _ in 0..samples {
                if let Some(event) = keys.sample(pins, sleeping) {
                    sleeping = event == Event::Sleep;
                    events.push(event);
                }
            }
        }
        assert_eq!(
            events,
            [Event::Sleep, Event::Wake, Event::Button(Button::Middle)]
        );
    }
}
