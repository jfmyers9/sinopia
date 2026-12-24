use super::*;
use sinopia_core::Input;
use sinopia_esp32::{
    sdcard::{Session, ShelfLabels},
    x4::App,
};

const QY: [u8; 6] = [0x13, 0, 0, 1, 0xff, 0xff];

struct Mock {
    probe: [[u8; 6]; 2],
    resets: Vec<u32>,
    writes: Vec<(u8, Vec<u8>)>,
    clock: u64,
    command_at: u64,
    stuck_on: Option<u8>,
    fail_on: Option<u8>,
    missing_pulse: bool,
    frozen: bool,
}

impl Default for Mock {
    fn default() -> Self {
        Self {
            probe: [QY; 2],
            resets: vec![],
            writes: vec![],
            clock: 0,
            command_at: 0,
            stuck_on: None,
            fail_on: None,
            missing_pulse: false,
            frozen: false,
        }
    }
}

impl Bus for &mut Mock {
    fn read(&mut self, op: u8, bytes: &mut [u8]) -> io::Result<()> {
        let reply = &self.probe[self.resets.len() - 1];
        match op {
            0x71 => bytes.copy_from_slice(&reply[..1]),
            0x70 => bytes.copy_from_slice(&reply[1..]),
            _ => panic!("unexpected probe"),
        }
        Ok(())
    }

    fn write(&mut self, data: bool, bytes: &[u8]) -> io::Result<()> {
        assert!(bytes.len() <= 100);
        if data {
            self.writes.last_mut().unwrap().1.extend_from_slice(bytes);
        } else {
            assert_eq!(bytes.len(), 1);
            self.command_at = self.clock;
            self.writes.push((bytes[0], vec![]));
            if Some(bytes[0]) == self.fail_on {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
        }
        Ok(())
    }

    fn reset(&mut self, _: u32, low: u32, _: u32) -> io::Result<()> {
        self.resets.push(low);
        Ok(())
    }

    fn busy(&self) -> bool {
        self.writes.last().is_some_and(|(op, _)| {
            Some(*op) == self.stuck_on
                || (*op == 0x12
                    && !self.missing_pulse
                    && (2..42).contains(&(self.clock - self.command_at)))
        })
    }

    fn now_ms(&self) -> u64 {
        self.clock
    }

    fn delay(&mut self, ms: u32) {
        if !self.frozen {
            self.clock += u64::from(ms);
        }
    }
}

fn frame() -> Frame {
    Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap()
}

#[test]
fn probe_only_and_unknown_or_inconsistent_controller_never_initialize() {
    let mut bus = Mock::default();
    assert!(Panel::open(&mut bus, false).unwrap().is_none());
    assert_eq!(bus.resets, [1, 50]);
    assert!(bus.writes.is_empty());
    for bad in [
        [0; 6],
        [255; 6],
        [0x12, 0, 0, 1, 255, 255],
        [0x13, 0, 0, 2, 255, 255],
        [0x13, 0, 0, 0x40, 255, 255],
        [0x13, 0, 0, 1, 255, 0],
    ] {
        for pass in 0..2 {
            let mut bus = Mock::default();
            bus.probe[pass] = bad;
            assert!(Panel::open(&mut bus, true).is_err());
            assert!(bus.writes.is_empty());
        }
    }
}

#[test]
fn full_update_uses_reversed_visible_rows_and_white_gate_padding() {
    let mut bus = Mock::default();
    let mut page = frame();
    page.clear();
    page.set_gray(479, 799, 0);
    page.set_gray(0, 0, 0);
    Panel::open(&mut bus, true)
        .unwrap()
        .unwrap()
        .present(&page)
        .unwrap();
    assert_eq!(bus.resets, [1, 50, 10]);
    assert_eq!(
        bus.writes.iter().map(|w| w.0).collect::<Vec<_>>(),
        [
            0x00, 0x61, 0x65, 0x03, 0x30, 0x06, 0xe1, 0xe3, 0x13, 0x10, 0x50, 0xe0, 0xe5, 0x00,
            0x04, 0x82, 0x12, 0x50, 0x02
        ]
    );
    assert_eq!(bus.writes[1].1, [3, 32, 2, 88]);
    let new = &bus.writes[8].1;
    assert_eq!(new.len(), 60_000);
    assert_eq!(new[0], 0x7f);
    assert_eq!(new[47_999], 0xfe);
    assert!(
        new[1..47_999]
            .iter()
            .chain(&new[48_000..])
            .all(|&v| v == 0xff)
    );
    assert_eq!(bus.writes[9].1, vec![0xff; 60_000]);
    assert_eq!(bus.writes[13].1, [0x1f, 0x48]);
    assert_eq!(bus.writes[15].1, [0x14]);
}

#[test]
fn missing_busy_or_bus_error_after_power_on_attempts_power_off_once() {
    for fail_on in [None, Some(0x82), Some(0x12)] {
        let mut bus = Mock {
            missing_pulse: true,
            fail_on,
            ..Mock::default()
        };
        let err = Panel::open(&mut bus, true)
            .unwrap()
            .unwrap()
            .present(&frame())
            .unwrap_err();
        assert_eq!(
            err.kind(),
            if fail_on.is_none() {
                io::ErrorKind::TimedOut
            } else {
                io::ErrorKind::BrokenPipe
            }
        );
        assert_eq!(bus.writes.last().unwrap().0, 0x02);
        assert_eq!(bus.writes.iter().filter(|w| w.0 == 0x02).count(), 1);
    }
}

#[test]
fn stuck_busy_never_receives_another_command_even_with_a_stalled_timer() {
    for op in [0x04, 0x12, 0x02] {
        let mut bus = Mock {
            stuck_on: Some(op),
            frozen: true,
            ..Mock::default()
        };
        let err = Panel::open(&mut bus, true)
            .unwrap()
            .unwrap()
            .present(&frame())
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert_eq!(bus.writes.last().unwrap().0, op);
    }
}

#[test]
fn page_keys_use_real_session_and_failed_power_off_never_commits_a_turn() {
    let mut bus = Mock::default();
    let mut panel = Panel::open(&mut bus, true).unwrap().unwrap();
    let frame = frame();
    let session = Session::open(None, &frame, |_| {}).unwrap();
    let mut app = App::new(session, frame).unwrap();
    app.start(&mut panel).unwrap();
    let mut keys = PageKeys::default();
    let mut events = vec![];
    for (levels, count) in [
        ((true, true), 4),
        ((false, false), 90),
        ((true, true), 4),
        ((true, false), 4),
        ((true, true), 4),
        ((false, true), 4),
        ((true, true), 4),
    ] {
        events.extend((0..count).filter_map(|_| page_key(&mut keys, levels.0, levels.1)));
    }
    assert_eq!(
        events,
        [
            Event::Button(Button::Page(Input::Next)),
            Event::Button(Button::Page(Input::Previous))
        ]
    );
    let labels = &ShelfLabels::BUTTONS;
    app.step(&mut panel, events[0], labels).unwrap();
    let previous = app.session().displayed().unwrap();
    assert_eq!(previous.chapter, Some(1));
    panel.0.stuck_on = Some(0x02);
    assert!(app.step(&mut panel, events[1], labels).is_err());
    assert_eq!(app.session().displayed(), Some(previous));
}
