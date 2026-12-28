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
    #[cfg(feature = "x4-daily")]
    gauge: Gauge,
}

#[cfg(feature = "x4-daily")]
#[derive(Default)]
struct Gauge {
    registers: [u8; 12],
    level: Option<i32>,
    reads: Vec<u8>,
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

    #[cfg(feature = "x4-daily")]
    pub(super) fn gauge_read(&mut self, reg: u8) -> io::Result<u8> {
        self.gauge.reads.push(reg);
        if self.fail == Some(reg.into()) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(self.gauge.registers[reg as usize])
    }

    #[cfg(feature = "x4-daily")]
    pub(super) fn input_level(&self, pin: i32) -> io::Result<i32> {
        assert_eq!(pin, 21);
        self.gauge.level.ok_or(io::ErrorKind::Other.into())
    }
}

#[cfg(feature = "x4-daily")]
#[test]
fn battery_checks_running_profile_and_live_active_high_stat() {
    let mut touch = Touch::open().unwrap();
    assert!(touch.bus.gauge.reads.is_empty());
    for (version, percent, level) in [(0x0d, 0, 1), (0x0f, 100, 0), (0x0d, 37, 0), (0x0f, 37, 1)] {
        touch.bus.gauge.registers[0] = version;
        touch.bus.gauge.registers[4] = percent;
        touch.bus.gauge.registers[0x0b] = 0x85;
        touch.bus.gauge.level = Some(level);
        touch.bus.gauge.reads.clear();
        assert_eq!(touch.battery(), Some((percent, level == 1)));
        assert_eq!(touch.bus.gauge.reads, [0, 8, 0x0b, 4]);
    }
    for (reg, bad) in [
        (0, 0xa0),
        (0, 0xff),
        (0, 0x0e),
        (8, 0x30),
        (8, 0xf0),
        (0x0b, 0x7f),
        (4, 101),
        (4, 255),
    ] {
        let good = touch.bus.gauge.registers[reg];
        touch.bus.gauge.registers[reg] = bad;
        assert_eq!(touch.battery(), None);
        touch.bus.gauge.registers[reg] = good;
    }
    assert_eq!(touch.bus.reads, [PRODUCT]);
    assert_eq!(touch.bus.clears, 0);
}

#[cfg(feature = "x4-daily")]
#[test]
fn gauge_errors_preserve_the_attached_touch_and_pending_gesture() {
    let mut touch = Touch::identify(Mock {
        responds: Some((false, 0x14)),
        ..Mock::default()
    })
    .unwrap();
    touch.bus.gauge.registers[0] = 0x0d;
    touch.bus.gauge.registers[0x0b] = 0x80;
    touch.bus.gauge.registers[4] = 64;
    for (fail, level, count) in [
        (Some(0), Some(1), 1),
        (Some(8), Some(1), 2),
        (Some(0x0b), Some(1), 3),
        (Some(4), Some(1), 4),
        (None, None, 4),
        (None, Some(-1), 4),
    ] {
        point(&mut touch, 120, 320);
        touch.bus.fail = fail;
        touch.bus.gauge.level = level;
        touch.bus.gauge.reads.clear();
        assert_eq!(touch.battery(), None);
        assert_eq!(touch.bus.gauge.reads.len(), count);
        assert_eq!(touch.bus.attached, Some(0x14));
        assert_eq!(
            status(&mut touch, 0x80),
            Some(Event::Touch(Gesture::Tap(120, 320)))
        );
        touch.bus.fail = None;
        touch.bus.gauge.level = Some(1);
        assert_eq!(touch.battery(), Some((64, true)));
    }
    assert_eq!(touch.bus.probes, [(false, 0x5d), (false, 0x14)]);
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

fn fresh_tap(touch: &mut Touch) {
    point(touch, 240, 400);
    assert_eq!(
        status(touch, 0x80),
        Some(Event::Touch(Gesture::Tap(240, 400)))
    );
}

#[test]
fn boot_refresh_drains_only_the_pending_report_and_waits_for_lift() {
    for pending in [0x81, 0x90, 0x82, 0x91, 0xff] {
        let mut touch = Some(Touch::open().unwrap());
        let bus = &mut touch.as_mut().unwrap().bus;
        bus.status = pending;
        bus.reads.clear();
        after_refresh(&mut touch);
        let device = touch.as_mut().unwrap();
        assert_eq!(device.bus.reads, [STATUS]);
        assert_eq!(device.bus.clears, 1);
        assert_eq!(device.bus.status, 0);
        // A held finger or Home can produce more reports on the new frame.
        if pending == 0x90 {
            assert_eq!(status(device, 0x90), None);
        } else {
            point(device, 32, 400);
        }
        assert_eq!(status(device, 0x80), None);
        fresh_tap(device);
    }
}

#[test]
fn quiet_refresh_keeps_idle_ready_but_cancels_partial_gestures() {
    for quiet in [0, 1, 0x10] {
        let mut touch = Some(Touch::open().unwrap());
        touch.as_mut().unwrap().bus.status = quiet;
        after_refresh(&mut touch);
        let device = touch.as_mut().unwrap();
        assert_eq!(device.bus.reads, [PRODUCT, STATUS]);
        assert_eq!(device.bus.clears, 0);
        fresh_tap(device);
    }

    for (home, moved, elapsed) in [
        (false, false, 50),   // tap
        (false, true, 50),    // swipe
        (false, false, 6000), // hold
        (true, false, 6000),
    ] {
        let mut touch = Some(Touch::open().unwrap());
        let device = touch.as_mut().unwrap();
        if home {
            assert_eq!(status(device, 0x90), None);
        } else {
            point(device, 32, 400);
        }
        device.bus.ms = elapsed;
        let before = device.bus.clears;
        after_refresh(&mut touch);
        after_refresh(&mut touch); // another redraw before release
        let device = touch.as_mut().unwrap();
        assert_eq!(device.bus.clears, before);
        // A continuing swipe must not restart as a tap on the new screen.
        if moved {
            point(device, 420, 400);
        }
        assert_eq!(status(device, 0x80), None);
        fresh_tap(device);
    }
}

#[test]
fn release_during_settings_transition_rearms_immediately() {
    let mut touch = Some(Touch::open().unwrap());
    let device = touch.as_mut().unwrap();
    point(device, 30, 400);
    device.bus.status = 0x80;
    after_refresh(&mut touch);
    let device = touch.as_mut().unwrap();
    assert_eq!(device.bus.clears, 2);
    fresh_tap(device);
    assert_eq!(status(device, 0x90), None);
    assert_eq!(
        status(device, 0x80),
        Some(Event::Button(Button::HoldMiddle))
    );
}

#[test]
fn idle_status_timeout_on_preview_refresh_keeps_first_fresh_tap_and_home() {
    let mut touch = Some(Touch::open().unwrap());
    touch.as_mut().unwrap().bus.fail = Some(STATUS);
    after_refresh(&mut touch);
    let device = touch
        .as_mut()
        .expect("a timeout must not drop the shared bus");
    device.bus.fail = None;
    device.bus.ms = 20;
    assert_eq!(sample(&mut touch, false), None);
    let bus = &mut touch.as_mut().unwrap().bus;
    assert_eq!(bus.reads, [PRODUCT, STATUS, PRODUCT, STATUS]);
    // Exercise the real input dispatch path for the preview's Use as default
    // button and the capacitive Home pad, including release on each.
    bus.status = 0x81;
    bus.point = [240, 0, 32, 2, 0, 0, 0, 0];
    assert_eq!(sample(&mut touch, false), None);
    touch.as_mut().unwrap().bus.status = 0x80;
    assert_eq!(
        sample(&mut touch, false),
        Some(Event::Touch(Gesture::Tap(240, 544)))
    );
    touch.as_mut().unwrap().bus.status = 0x90;
    assert_eq!(sample(&mut touch, false), None);
    touch.as_mut().unwrap().bus.status = 0x80;
    assert_eq!(
        sample(&mut touch, false),
        Some(Event::Button(Button::HoldMiddle))
    );
}

#[test]
fn retry_requires_a_successful_clear_and_keeps_the_shared_bus() {
    let mut touch = Some(Touch::open().unwrap());
    let bus = &mut touch.as_mut().unwrap().bus;
    bus.status = 0x90;
    bus.fail_clear = true;
    after_refresh(&mut touch);
    touch.as_mut().unwrap().bus.ms = 20;
    assert_eq!(sample(&mut touch, false), None);
    let device = touch.as_mut().unwrap();
    assert_eq!(device.bus.clears, 2);
    #[cfg(feature = "x4-daily")]
    {
        assert_eq!(device.take_retry(), (true, 0));
        assert_eq!(device.take_retry(), (false, 0));
        device.bus.gauge.registers[0] = 0x0d;
        device.bus.gauge.registers[4] = 78;
        device.bus.gauge.registers[0x0b] = 0x80;
        device.bus.gauge.level = Some(0);
        assert_eq!(device.battery(), Some((78, false)));
    }
    device.bus.fail_clear = false;
    device.bus.ms = 59;
    after_refresh(&mut touch);
    assert_eq!(touch.as_ref().unwrap().bus.clears, 2);
    touch.as_mut().unwrap().bus.ms = 60;
    assert_eq!(sample(&mut touch, false), None);
    let device = touch.as_mut().unwrap();
    assert_eq!(device.bus.clears, 3);
    #[cfg(feature = "x4-daily")]
    {
        assert_eq!(device.take_retry(), (false, 2));
        assert_eq!(device.take_retry(), (false, 0));
    }
    assert_eq!(status(device, 0x80), None);
    fresh_tap(device);
}

#[test]
fn recovery_discards_interrupted_contacts_including_home_and_failed_clears() {
    for (fail, report, suppress) in [
        (Some(STATUS), 0x90, false),
        (Some(POINT), 0x81, false),
        (None, 0x80, false),
        (None, 0x81, true),
        (None, 0x90, true),
    ] {
        let mut touch = Some(Touch::open().unwrap());
        let device = touch.as_mut().unwrap();
        if report == 0x90 {
            assert_eq!(status(device, 0x90), None);
        } else {
            point(device, 120, 320);
        }
        device.bus.status = report;
        device.bus.fail = fail;
        device.bus.fail_clear = fail.is_none();
        assert_eq!(sample(&mut touch, suppress), None);
        let bus = &mut touch.as_mut().unwrap().bus;
        bus.fail = None;
        bus.fail_clear = false;
        bus.ms = 20;
        assert_eq!(sample(&mut touch, false), None);
        let device = touch.as_mut().unwrap();
        assert_eq!(device.bus.status, 0);
        assert_eq!(status(device, 0x80), None);
        fresh_tap(device);
    }
}

#[test]
fn persistent_faults_back_off_and_only_resume_on_the_original_controller() {
    let mut touch = Some(
        Touch::identify(Mock {
            responds: Some((true, 0x14)),
            ..Mock::default()
        })
        .unwrap(),
    );
    let bus = &mut touch.as_mut().unwrap().bus;
    bus.reads.clear();
    bus.fail = Some(STATUS);
    assert_eq!(sample(&mut touch, false), None);
    let bus = &mut touch.as_mut().unwrap().bus;
    bus.fail = None;
    bus.responds = None;
    bus.status = 0x90;
    for ms in 1..=10_000 {
        touch.as_mut().unwrap().bus.ms = ms;
        assert_eq!(sample(&mut touch, ms % 2 == 0), None);
    }
    let bus = &mut touch.as_mut().unwrap().bus;
    assert!(bus.reads.len() < 20);
    assert!(bus.reads[1..].iter().all(|&r| r == PRODUCT));
    assert_eq!(bus.clears, 0);
    assert_eq!(bus.attached, Some(0x14));
    bus.responds = Some((true, 0x14));
    bus.ms += 2000;
    assert_eq!(sample(&mut touch, false), None);
    let device = touch.as_mut().unwrap();
    assert_eq!(device.bus.clears, 1);
    assert_eq!(status(device, 0x80), None);
    fresh_tap(device);
}

#[test]
fn suppressed_contacts_cannot_survive_wake() {
    let mut touch = Some(Touch::open().unwrap());
    for contact in [0x81, 0x90] {
        touch.as_mut().unwrap().bus.status = contact;
        assert_eq!(sample(&mut touch, true), None);
        touch.as_mut().unwrap().bus.status = 0x80;
        assert_eq!(sample(&mut touch, false), None);
    }
    assert_eq!(touch.as_ref().unwrap().bus.clears, 4);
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
    for (x, y) in [
        (0, 0),
        (0, 799),
        (479, 0),
        (479, 799),
        (240, 162), // second shelf row
    ] {
        touch.bus.reads.clear();
        let before = touch.bus.clears;
        point(&mut touch, x, y);
        assert_eq!(status(&mut touch, 1), None);
        assert_eq!(
            status(&mut touch, 0x80),
            Some(Event::Touch(Gesture::Tap(x, y)))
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
        Some(Event::Touch(Gesture::Hold(300, 400)))
    );
    point(&mut touch, 30, 400);
    point(&mut touch, 300, 400);
    assert_eq!(
        status(&mut touch, 0x80),
        Some(Event::Touch(Gesture::Swipe(Direction::Right)))
    );
}

#[test]
fn selection_preserves_diagonal_and_short_drags_only_on_clean_release() {
    let mut touch = Touch::open().unwrap();
    touch.selecting = true;
    for end in [(82, 87), (300, 285)] {
        point(&mut touch, 66, 79);
        point(&mut touch, end.0, end.1);
        assert_eq!(status(&mut touch, 0x80), Some(Event::Drag((66, 79), end)));
        assert_eq!(status(&mut touch, 0x80), None);
    }
    point(&mut touch, 66, 79);
    point(&mut touch, 200, 250);
    assert_eq!(status(&mut touch, 0x82), None);
    assert_eq!(status(&mut touch, 0x80), None);
    touch.selecting = false;
    point(&mut touch, 66, 79);
    point(&mut touch, 200, 250);
    assert_eq!(status(&mut touch, 0x80), None);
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
