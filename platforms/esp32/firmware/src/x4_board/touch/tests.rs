use super::*;
use sinopia_core::touch::{Direction, Gesture};
use sinopia_esp32::waveshare::Button;

#[derive(Default)]
pub(super) struct Mock {
    alternate: bool,
    attached: Option<u16>,
    probes: Vec<(bool, u16)>,
    responds: Option<(bool, u16)>,
    status: u8,
    point: [u8; 8],
    reads: Vec<u16>,
    clears: usize,
    ms: u64,
    fail: Option<u16>,
    fail_clear: bool,
}

impl Mock {
    pub(super) fn open() -> io::Result<Self> {
        Ok(Self {
            responds: Some((false, 0x5d)),
            ..Self::default()
        })
    }

    pub(super) fn reset(&mut self, alternate: bool) -> io::Result<()> {
        assert_eq!(self.attached, None);
        self.alternate = alternate;
        Ok(())
    }

    pub(super) fn attach(&mut self, address: u16) -> io::Result<()> {
        assert!(self.attached.replace(address).is_none());
        self.probes.push((self.alternate, address));
        assert!(self.probes.len() <= 4);
        Ok(())
    }

    pub(super) fn detach(&mut self) -> io::Result<()> {
        assert!(self.attached.take().is_some());
        Ok(())
    }

    pub(super) fn read(&mut self, reg: u16, bytes: &mut [u8]) -> io::Result<()> {
        let address = self.attached.unwrap();
        self.reads.push(reg);
        if self.fail == Some(reg) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match reg {
            0x8140 if self.responds == Some((self.alternate, address)) => {
                bytes.copy_from_slice(b"911")
            }
            0x8140 => bytes.fill(0xff),
            0x814e => bytes.copy_from_slice(&[self.status]),
            0x8150 if self.status == 0x81 => bytes.copy_from_slice(&self.point),
            _ => panic!("unexpected register read"),
        }
        Ok(())
    }

    pub(super) fn write(&mut self, bytes: &[u8; 3]) -> io::Result<()> {
        assert_eq!(bytes, &[0x81, 0x4e, 0]);
        assert_ne!(self.status & 0x80, 0);
        self.clears += 1;
        if self.fail_clear {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.status = 0;
        Ok(())
    }

    pub(super) fn now_ms(&self) -> u64 {
        self.ms
    }
}

fn point(touch: &mut Touch, x: u16, y: u16) {
    let [xl, xh] = x.to_le_bytes();
    let [yl, yh] = y.to_le_bytes();
    touch.bus.status = 0x81;
    touch.bus.point = [xl, xh, yl, yh, 255, 254, 253, 252];
    assert_eq!(touch.poll().unwrap(), None);
}

fn status(touch: &mut Touch, status: u8) -> Option<Event> {
    touch.bus.status = status;
    touch.poll().unwrap()
}

#[test]
fn suppressed_contacts_cannot_survive_wake_and_bus_failure_leaves_keys_available() {
    let mut touch = Some(Touch::open().unwrap());
    for contact in [0x81, 0x90] {
        touch.as_mut().unwrap().bus.status = contact;
        assert_eq!(sample(&mut touch, true), None);
        touch.as_mut().unwrap().bus.status = 0x80;
        assert_eq!(sample(&mut touch, false), None);
    }
    assert_eq!(touch.as_ref().unwrap().bus.clears, 4);
    touch.as_mut().unwrap().bus.fail = Some(STATUS);
    assert_eq!(sample(&mut touch, false), None);
    assert!(touch.is_none());
    assert_eq!(sample(&mut touch, false), None);
}

#[test]
fn probe_only_known_addresses_and_require_gt911_identity() {
    let touch = Touch::open().unwrap();
    assert_eq!(touch.bus.probes, [(false, 0x5d)]);
    let touch = Touch::identify(Mock {
        responds: Some((true, 0x14)),
        ..Mock::default()
    })
    .unwrap();
    assert_eq!(
        touch.bus.probes,
        [(false, 0x5d), (false, 0x14), (true, 0x5d), (true, 0x14)]
    );
    assert_eq!(touch.bus.clears, 0);
    for fail in [None, Some(PRODUCT)] {
        assert!(
            Touch::identify(Mock {
                fail,
                ..Mock::default()
            })
            .is_err()
        );
    }
}

#[test]
fn raw_corners_use_portrait_pixels_and_taps_need_an_acknowledged_release() {
    let mut touch = Touch::open().unwrap();
    for (x, y, u, v) in [
        (0, 0, 479, 799),
        (0, 799, 479, 0),
        (479, 0, 0, 799),
        (479, 799, 0, 0),
        (239, 637, 240, 162), // second shelf row
    ] {
        touch.bus.reads.clear();
        let before = touch.bus.clears;
        point(&mut touch, x, y);
        assert_eq!(status(&mut touch, 1), None);
        assert_eq!(
            status(&mut touch, 0x80),
            Some(Event::Touch(Gesture::Tap(u, v)))
        );
        assert_eq!(touch.bus.reads, [STATUS, POINT, STATUS, STATUS]);
        assert_eq!(touch.bus.clears, before + 2);
        assert_eq!(status(&mut touch, 0x80), None);
    }
}

#[test]
fn hold_and_swipe_use_shared_classifier_and_elapsed_time() {
    let mut touch = Touch::open().unwrap();
    point(&mut touch, 300, 400);
    touch.bus.ms = 500;
    assert_eq!(status(&mut touch, 0), None);
    assert_eq!(
        status(&mut touch, 0x80),
        Some(Event::Touch(Gesture::Hold(179, 399)))
    );
    point(&mut touch, 30, 400);
    point(&mut touch, 300, 400);
    assert_eq!(
        status(&mut touch, 0x80),
        Some(Event::Touch(Gesture::Swipe(Direction::Left)))
    );
}

#[test]
fn home_releases_once_and_never_mixes_with_touch() {
    let mut touch = Touch::open().unwrap();
    for value in [0x90, 0x10, 0, 0x90] {
        assert_eq!(status(&mut touch, value), None);
    }
    assert_eq!(
        status(&mut touch, 0x80),
        Some(Event::Button(Button::HoldMiddle))
    );
    assert_eq!(status(&mut touch, 0x80), None);
    assert_eq!(touch.bus.clears, 4);
    assert!(!touch.bus.reads.contains(&POINT));
    for sequence in [[0x90, 0x81], [0x81, 0x90], [0x91, 0x90], [0x82, 0x81]] {
        for value in sequence.into_iter().chain([0x80]) {
            assert_eq!(status(&mut touch, value), None);
        }
    }
}

#[test]
fn invalid_coordinates_and_counts_cancel_until_clean_release() {
    let mut touch = Touch::open().unwrap();
    for (x, y) in [(480, 0), (0, 800), (65535, 65535)] {
        point(&mut touch, x, y);
        point(&mut touch, 42, 42);
        assert_eq!(status(&mut touch, 0x80), None);
    }
    touch.bus.reads.clear();
    let before = touch.bus.clears;
    for value in [0x82, 0x8f, 0x91, 0xff, 0x80] {
        assert_eq!(status(&mut touch, value), None);
    }
    assert_eq!(touch.bus.reads, [STATUS; 5]);
    assert_eq!(touch.bus.clears, before + 5);
}

#[test]
fn failed_transfers_never_complete_or_replay_an_action() {
    for fail in [Some(STATUS), Some(POINT), None] {
        let mut touch = Touch::open().unwrap();
        point(&mut touch, 42, 42);
        touch.bus.fail = fail;
        touch.bus.fail_clear = fail.is_none();
        touch.bus.status = if fail == Some(POINT) { 0x81 } else { 0x80 };
        assert!(touch.poll().is_err());
        assert_eq!(touch.bus.clears, if fail == Some(STATUS) { 1 } else { 2 });
        touch.bus.fail = None;
        touch.bus.fail_clear = false;
        assert_eq!(status(&mut touch, 0x80), None);
        assert_eq!(status(&mut touch, 0x90), None);
        touch.bus.fail_clear = true;
        touch.bus.status = 0x80;
        assert!(touch.poll().is_err());
        touch.bus.fail_clear = false;
        assert_eq!(touch.poll().unwrap(), None);
        point(&mut touch, 42, 42);
        assert!(matches!(
            status(&mut touch, 0x80),
            Some(Event::Touch(Gesture::Tap(..)))
        ));
    }
}
