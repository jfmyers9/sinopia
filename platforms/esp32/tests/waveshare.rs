use sinopia_core::{Display, Frame, PixelFormat};
use sinopia_esp32::{
    checksum,
    waveshare::{Bus, Button, Error, Scene, Waveshare, framebuffer},
};

#[cfg(feature = "sdcard")]
#[path = "support/card.rs"]
mod card;
#[cfg(feature = "sdcard")]
#[path = "waveshare/resume.rs"]
mod resume;

#[derive(Default)]
enum Fault {
    #[default]
    None,
    WrongChip,
    Spi,
    AlwaysHigh,
    AlwaysLow,
    StuckOnRefresh,
}

#[derive(Default)]
struct Probe {
    fault: Fault,
    time: u64,
    activation: Option<u64>,
    resets: Vec<bool>,
    commands: Vec<(u8, Vec<u8>)>,
    writes: Vec<(u8, u8)>,
    parked: bool,
}

impl Bus for &mut Probe {
    type Error = &'static str;

    fn read_pmic(&mut self, register: u8) -> Result<u8, Self::Error> {
        Ok(match register {
            0x03 if matches!(self.fault, Fault::WrongChip) => 0xff,
            0x03 => 0x4a,
            0x90 => 0xb1,
            0x94 => 0x80,
            _ => panic!("unexpected register"),
        })
    }

    fn write_pmic(&mut self, register: u8, value: u8) -> Result<(), Self::Error> {
        self.writes.push((register, value));
        Ok(())
    }

    fn reset_level(&mut self, high: bool) -> Result<(), Self::Error> {
        self.resets.push(high);
        Ok(())
    }

    fn busy(&self) -> bool {
        match self.fault {
            Fault::AlwaysHigh => true,
            Fault::AlwaysLow => false,
            Fault::StuckOnRefresh => self.activation.is_some(),
            _ => self
                .activation
                .is_some_and(|start| (20..2200).contains(&(self.time - start))),
        }
    }

    fn write(&mut self, data: bool, bytes: &[u8]) -> Result<(), Self::Error> {
        assert!(!self.busy());
        assert!((1..=64).contains(&bytes.len()));
        if data {
            let (opcode, args) = self.commands.last_mut().unwrap();
            if matches!(self.fault, Fault::Spi) && *opcode == 0x24 && !args.is_empty() {
                return Err("SPI");
            }
            args.extend_from_slice(bytes);
        } else {
            assert_eq!(bytes.len(), 1);
            self.commands.push((bytes[0], vec![]));
            if bytes[0] == 0x20 {
                self.activation = Some(self.time);
            }
        }
        Ok(())
    }

    fn park(&mut self) -> Result<(), Self::Error> {
        self.parked = true;
        Ok(())
    }

    fn now_ms(&self) -> u64 {
        self.time
    }

    fn delay_ms(&mut self, ms: u32) {
        self.time += u64::from(ms);
        assert!(self.time < 12_000, "unbounded wait");
    }
}

#[test]
fn full_refresh_matches_both_ram_planes_and_waits_before_sleep() {
    let mut frame = framebuffer().unwrap();
    for scene in Scene::SEQUENCE {
        scene.render(&mut frame, |_| {}).unwrap();
        assert_eq!(checksum(&frame), scene.desktop_crc32());
        let mut probe = Probe::default();
        Waveshare::new(&mut probe).present(&frame).unwrap();
        assert_eq!(probe.writes, [(0x94, 0x9c), (0x90, 0xb5), (0x90, 0xb1)]);
        assert_eq!(probe.resets, [true, false, true]);
        assert!(probe.parked);
        assert!(probe.time >= probe.activation.unwrap() + 2200 + 100);
        let commands: Vec<_> = probe.commands.iter().map(|(op, _)| *op).collect();
        assert_eq!(
            commands,
            [
                0x12, 0x18, 0x0c, 0x01, 0x3c, 0x11, 0x44, 0x45, 0x4e, 0x4f, 0x24, 0x4e, 0x4f, 0x26,
                0x22, 0x20, 0x10,
            ]
        );
        let args = |index: usize| probe.commands[index].1.as_slice();
        assert_eq!(args(6), [0, 0, 0x1f, 3]);
        assert_eq!(args(7), [0xdf, 1, 0, 0]);
        for i in [8, 9, 11, 12] {
            assert_eq!(args(i), [0, 0]);
        }
        assert_eq!(args(10), frame.pixels());
        assert_eq!(args(13), frame.pixels());
        assert_eq!(args(14), [0xf7]);
        assert_eq!(args(16), [1]);
    }
}

#[test]
fn no_power_writes_for_wrong_geometry_format_or_chip() {
    let mut probe = Probe {
        fault: Fault::WrongChip,
        ..Default::default()
    };
    let mut panel = Waveshare::new(&mut probe);
    let portrait = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
    let gray = Frame::new(800, 480, 384_000).unwrap();
    assert_eq!(panel.present(&portrait), Err(Error::InvalidFrame));
    assert_eq!(panel.present(&gray), Err(Error::InvalidFrame));
    assert_eq!(
        panel.present(&framebuffer().unwrap()),
        Err(Error::UnexpectedPmic(0xff))
    );
    assert!(probe.writes.is_empty() && probe.commands.is_empty());
}

#[test]
fn failed_updates_are_bounded_and_turn_off_the_rail() {
    for (fault, expected) in [
        (Fault::AlwaysHigh, Error::BusyTimeout),
        (Fault::AlwaysLow, Error::NoBusySignal),
        (Fault::StuckOnRefresh, Error::BusyTimeout),
        (Fault::Spi, Error::Bus("SPI")),
    ] {
        let mut probe = Probe {
            fault,
            ..Default::default()
        };
        let result = Waveshare::new(&mut probe).present(&framebuffer().unwrap());
        assert_eq!(result, Err(expected));
        assert!(probe.parked);
        assert_eq!(probe.writes.last(), Some(&(0x90, 0xb1)));
        assert!(!probe.commands.iter().any(|(op, _)| *op == 0x10));
        if matches!(probe.fault, Fault::Spi) {
            assert!(probe.activation.is_none());
        }
    }
}

#[test]
fn tools_hold_consumes_staggered_presses_and_releases() {
    use sinopia_core::Input;
    use sinopia_esp32::waveshare::Buttons;
    let mut keys = Buttons::for_reader();
    let mut sample = |up, down, count| {
        (0..count)
            .filter_map(|_| keys.sample(up, false, down))
            .collect::<Vec<_>>()
    };
    assert!(sample(true, true, 100).is_empty()); // Held at boot
    for first_up in [true, false] {
        assert!(sample(false, false, 4).is_empty());
        assert!(sample(first_up, !first_up, 20).is_empty());
        assert!(sample(true, true, 2).is_empty());
        assert!(sample(first_up, !first_up, 1).is_empty()); // Contact bounce
        assert!(sample(true, true, 80).is_empty());
        assert_eq!(sample(true, true, 250), [Button::Tools]);
        assert!(sample(!first_up, first_up, 15).is_empty());
        assert!(sample(false, false, 4).is_empty());
        assert!(sample(true, true, 20).is_empty()); // Abandoned chord
        assert!(sample(first_up, !first_up, 8).is_empty());
        assert!(sample(false, false, 4).is_empty());
        assert!(sample(first_up, !first_up, 10).is_empty());
        let input = if first_up {
            Input::Previous
        } else {
            Input::Next
        };
        assert_eq!(sample(false, false, 4), [Button::Page(input)]);
    }
}

#[test]
fn side_buttons_require_a_clean_press_and_release() {
    use sinopia_core::Input;
    use sinopia_esp32::waveshare::Buttons;

    let mut keys = Buttons::default();
    let mut sample = |up, down, count| {
        (0..count)
            .filter_map(|_| keys.sample(up, false, down))
            .collect::<Vec<_>>()
    };
    assert!(sample(false, true, 50).is_empty()); // Held at boot
    assert!(sample(false, false, 4).is_empty());
    assert!(sample(false, true, 3).is_empty()); // Press bounce
    assert!(sample(false, false, 1).is_empty());
    assert_eq!(sample(false, true, 300), [Button::Page(Input::Next)]); // No repeat
    assert!(sample(false, false, 3).is_empty()); // Release bounce
    assert!(sample(false, true, 10).is_empty());
    assert!(sample(true, false, 10).is_empty()); // No neutral interval
    assert!(sample(false, false, 4).is_empty());
    assert!(sample(true, true, 6).is_empty()); // Chord
    assert!(sample(true, false, 10).is_empty());
    assert!(sample(false, false, 4).is_empty());
    assert_eq!(sample(true, false, 4), [Button::Page(Input::Previous)]);
}

#[test]
fn buttons_walk_the_entire_epub_in_both_directions_without_refreshing_at_edges() {
    use sinopia_core::{Input, controls::Change};
    use sinopia_esp32::{
        sample_screen,
        waveshare::{Buttons, handle_command, render_screen},
    };

    // Independent 800 × 480 desktop exports of the six pages of The Tide Clock.
    let pages = [
        0xe25c_794c,
        0x4a40_6388,
        0x2a73_5e3d,
        0xa10f_631e,
        0xd209_0b93,
        0x2e4d_8516,
    ];
    let mut frame = framebuffer().unwrap();
    let pixels = frame.pixels().as_ptr();
    let mut screen = sample_screen(&frame, |_| {}).unwrap();
    render_screen(&screen, &mut frame).unwrap();
    assert_eq!(checksum(&frame), pages[0]);
    let mut keys = Buttons::default();
    let mut press = |input: Input, expected: Option<u32>| {
        for _ in 0..4 {
            assert_eq!(keys.sample(false, false, false), None);
        }
        let mut probe = Probe::default();
        let before = screen.anchor();
        let mut changed = None;
        for _ in 0..12 {
            if let Some(Button::Page(key)) =
                keys.sample(input == Input::Previous, false, input == Input::Next)
            {
                assert_eq!(key, input);
                assert_eq!(changed, None);
                let mut display = Waveshare::new(&mut probe);
                let command = Button::Page(key).command(screen.menu_open());
                changed =
                    Some(handle_command(&mut screen, &mut frame, &mut display, command).unwrap());
            }
        }
        assert_eq!(
            changed,
            Some(if expected.is_some() {
                Change::Turned
            } else {
                Change::None
            })
        );
        assert_eq!(frame.pixels().as_ptr(), pixels);
        if let Some(crc) = expected {
            assert_ne!(screen.anchor(), before);
            assert_eq!(checksum(&frame), crc);
            assert_eq!(
                probe.commands.iter().filter(|(op, _)| *op == 0x20).count(),
                1
            );
        } else {
            assert_eq!(screen.anchor(), before);
            assert!(probe.commands.is_empty() && probe.writes.is_empty());
        }
    };
    press(Input::Previous, None);
    for &crc in &pages[1..] {
        press(Input::Next, Some(crc));
    }
    press(Input::Next, None);
    for &crc in pages[..pages.len() - 1].iter().rev() {
        press(Input::Previous, Some(crc));
    }
    press(Input::Previous, None);
    assert!(screen.reader().is_first());
}
