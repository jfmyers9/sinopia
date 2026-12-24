use super::*;
use std::{cell::Cell, rc::Rc};

#[derive(Default)]
pub(super) struct Pwm {
    output: Rc<Cell<[u32; 2]>>,
    fail_start: bool,
    fail_write: Option<usize>,
    writes: usize,
    stops: Rc<Cell<usize>>,
}

impl Pwm {
    pub(super) fn claim() -> io::Result<Self> {
        Ok(Self::default())
    }

    pub(super) fn start(&mut self) -> io::Result<()> {
        if self.fail_start {
            return Err(io::Error::other("second channel failed"));
        }
        Ok(())
    }

    pub(super) fn write(&mut self, channel: usize, duty: u32) -> io::Result<()> {
        let mut next = self.output.get();
        next[channel] = duty;
        assert!(next[0] + next[1] <= MAX, "transient over budget");
        self.output.set(next);
        self.writes += 1;
        if self.fail_write == Some(channel) {
            return Err(io::Error::other("update failed"));
        }
        Ok(())
    }

    pub(super) fn stop(&mut self) {
        self.output.set([0; 2]);
        self.stops.set(self.stops.get() + 1);
    }
}

#[test]
fn all_levels_have_one_shared_budget_and_distinct_steps() {
    let mut previous = 0;
    for brightness in 0..=100 {
        let [total, zero] = duties(brightness, 0).unwrap();
        assert_eq!(zero, 0);
        assert!(total <= MAX);
        if brightness > 0 {
            assert!(total > previous);
        }
        previous = total;
        let mut last_warm = 0;
        for warmth in 0..=100 {
            let [cool, warm] = duties(brightness, warmth).unwrap();
            assert_eq!(cool + warm, total);
            assert!(warm >= last_warm);
            last_warm = warm;
        }
        assert_eq!(last_warm, total);
    }
    assert_eq!(duties(0, 50).unwrap(), [0, 0]);
    assert_eq!(duties(1, 50).unwrap(), [0, 1]);
    assert_eq!(duties(100, 50).unwrap(), [511, 512]);
}

#[test]
fn reverse_mix_without_overdrive_then_drop_dark() {
    let mut light = Light::open().unwrap();
    let output = light.pwm.output.clone();
    assert_eq!(output.get(), [0; 2]);
    for warmth in [100, 0, 50, 100] {
        light.set(100, warmth).unwrap();
        assert_eq!(output.get(), duties(100, warmth).unwrap());
    }
    let writes = light.pwm.writes;
    light.set(100, 100).unwrap();
    for (brightness, warmth) in [(101, 0), (0, 101), (255, 255)] {
        assert_eq!(
            light.set(brightness, warmth).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert_eq!(light.pwm.writes, writes);
    assert_eq!(output.get(), [0, MAX]);
    light.set(0, 75).unwrap();
    assert_eq!(output.get(), [0; 2]);
    light.set(100, 50).unwrap();
    drop(light);
    assert_eq!(output.get(), [0; 2]);
}

#[test]
fn partial_setup_and_either_update_failure_stop_both_channels() {
    let pwm = Pwm {
        fail_start: true,
        ..Default::default()
    };
    let stops = pwm.stops.clone();
    assert!(Light::start(pwm).is_err());
    assert_eq!(stops.get(), 1);

    for channel in [0, 1] {
        let mut light = Light::open().unwrap();
        let stops = light.pwm.stops.clone();
        light.set(100, 0).unwrap();
        light.pwm.fail_write = Some(channel);
        assert!(light.set(100, 75).is_err());
        assert_eq!(light.pwm.output.get(), [0; 2]);
        assert_eq!(stops.get(), 1);
        assert_eq!(
            light.set(50, 0).unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );
        drop(light);
        assert_eq!(stops.get(), 1);
    }
}

#[derive(Default)]
pub(super) struct Wake {
    high: bool,
    fail_arm: bool,
    held: Vec<i32>,
    fail_pin: Option<i32>,
    pressed_during_setup: bool,
    calls: Vec<&'static str>,
}

impl Wake {
    pub(super) fn hold_high(&mut self, pin: i32) -> io::Result<()> {
        if self.fail_pin == Some(pin) {
            return Err(io::Error::other("hold failed"));
        }
        self.held.push(pin);
        Ok(())
    }

    pub(super) fn released(&self) -> bool {
        self.high
    }

    pub(super) fn arm(&mut self) -> io::Result<()> {
        self.calls.push("arm");
        if self.fail_arm {
            return Err(io::Error::other("invalid wake source"));
        }
        Ok(())
    }

    pub(super) fn settle(&mut self) {
        self.calls.push("settle");
        self.high = !self.pressed_during_setup;
    }

    pub(super) fn enter(&mut self) -> io::Result<()> {
        self.calls.push("enter");
        Err(io::Error::other("rejected"))
    }

    pub(super) fn disarm(&mut self) -> io::Result<()> {
        self.calls.push("disarm");
        Ok(())
    }
}

#[test]
fn held_power_or_failed_wake_setup_prevents_sleep() {
    assert_eq!(deep_sleep().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    let mut wake = Wake::default();
    assert!(sleep(&mut wake).is_err());
    assert!(wake.calls.is_empty());
    assert!(wake.held.is_empty());
    wake.high = true;
    wake.fail_arm = true;
    assert!(sleep(&mut wake).is_err());
    assert_eq!(wake.calls, ["arm"]);
}

#[test]
fn recheck_release_and_disarm_on_cancel_or_rejection() {
    let mut wake = Wake {
        high: true,
        pressed_during_setup: true,
        ..Default::default()
    };
    assert_eq!(
        sleep(&mut wake).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(wake.calls, ["arm", "settle", "disarm"]);
    wake.calls.clear();
    wake.high = true;
    wake.pressed_during_setup = false;
    assert_eq!(sleep(&mut wake).unwrap_err().to_string(), "rejected");
    assert_eq!(wake.calls, ["arm", "settle", "enter", "disarm"]);
}

#[test]
fn require_latch_and_inactive_rails_before_sleep() {
    for (n, pin) in [1, 2, 5, 14].into_iter().enumerate() {
        let mut wake = Wake {
            high: true,
            fail_pin: Some(pin),
            ..Wake::default()
        };
        assert!(sleep(&mut wake).is_err());
        assert_eq!(wake.held, [1, 2, 5, 14][..n]);
        assert!(wake.calls.is_empty());
    }
    let mut wake = Wake {
        high: true,
        ..Wake::default()
    };
    assert!(sleep(&mut wake).is_err()); // mock returns from deep sleep
    assert_eq!(wake.held, [1, 2, 5, 14]);
    assert_eq!(wake.calls, ["arm", "settle", "enter", "disarm"]);
}

#[test]
fn only_deep_sleep_ext1_on_the_top_power_button_counts_as_wake() {
    assert!(power_wake(true, true, 8));
    assert!(!power_wake(false, true, 8));
    assert!(!power_wake(true, false, 8));
    for mask in [0, 1, 1 << 7, 0x88] {
        assert!(!power_wake(true, true, mask));
    }
}
