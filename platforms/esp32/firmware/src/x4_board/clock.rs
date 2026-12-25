//! Sinopia's X4 Pro UTC clock. BM8563 on the shared I2C bus. Read the
//! control and calendar registers together. Only the main task owns I2C.
use std::{io, time::Duration};

pub(super) trait Calendar {
    fn snapshot(&mut self) -> io::Result<[u8; 9]>;
    fn write_calendar(&mut self, fields: [u8; 7]) -> io::Result<()>;
}

const DAY: u32 = 86_400;
const YEAR_2000: u32 = 946_684_800;

fn months(year: u32) -> [u32; 12] {
    // This chip profile covers 2000-2099, with no skipped leap year.
    let feb = if year.is_multiple_of(4) { 29 } else { 28 };
    [31, feb, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
}

fn midnight(year: u32, month: u32, day: u32) -> Option<u32> {
    if !(2024..=2099).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    let days = months(year);
    let m = month as usize - 1;
    if day == 0 || day > days[m] {
        return None;
    }
    let y = year - 2000;
    let prior = y * 365 + y.div_ceil(4) + days[..m].iter().sum::<u32>();
    Some(YEAR_2000 + (prior + day - 1) * DAY)
}

fn bcd(value: u8) -> Option<u32> {
    let (hi, lo) = (value >> 4, value & 15);
    (hi <= 9 && lo <= 9).then_some(u32::from(hi * 10 + lo))
}

pub(super) fn read(bus: &mut impl Calendar) -> Option<u32> {
    let [control, _, sec, min, hour, day, weekday, month, year] = bus.snapshot().ok()?;
    // Reject stop/test mode, low voltage, invalid digits, reserved bits and
    // the previous century. Bit 7 of seconds is the voltage-low indicator.
    if control != 0 || sec > 0x59 || min > 0x59 || hour > 0x23 || weekday > 6 {
        return None;
    }
    let date = midnight(2000 + bcd(year)?, bcd(month)?, bcd(day)?)?;
    Some(date + bcd(hour)? * 3600 + bcd(min)? * 60 + bcd(sec)?)
}

/// Confirm the chip is ticking across the existing display refresh. The
/// image date is only a lower bound. Never set the clock from a build date.
pub(super) fn ticking(first: u32, second: u32, elapsed: Duration, build: &[u8]) -> Option<u32> {
    let delta = second.checked_sub(first)?;
    if delta == 0 || elapsed.as_secs().abs_diff(delta.into()) > 1 {
        return None;
    }
    let date = std::str::from_utf8(build.get(..10)?).ok()?;
    let mut fields = date.split('-');
    let mut number = || fields.next()?.parse::<u32>().ok();
    let floor = midnight(number()?, number()?, number()?)?;
    (second >= floor).then_some(second)
}

fn encode(seconds: u32) -> Option<[u8; 7]> {
    if !(1_704_067_200..4_102_444_800).contains(&seconds) {
        return None;
    }
    let mut days = (seconds - YEAR_2000) / DAY;
    for year in 2000..=2099 {
        for (month, len) in months(year).into_iter().enumerate() {
            if days < len {
                let values = [
                    seconds % 60,
                    seconds / 60 % 60,
                    seconds / 3600 % 24,
                    days + 1,
                    (seconds / DAY + 4) % 7,
                    month as u32 + 1,
                    year - 2000,
                ];
                return Some(values.map(|v| ((v / 10) << 4 | (v % 10)) as u8));
            }
            days -= len;
        }
    }
    None
}

/// Only called after Sinopia accepted and installed network time. No
/// control, alarm, timer or output register may be changed by this path.
pub(super) fn store(bus: &mut impl Calendar, seconds: u32) -> bool {
    let Some(bytes) = encode(seconds) else {
        return false;
    };
    let Ok([0, ..]) = bus.snapshot() else {
        return false;
    };
    bus.write_calendar(bytes).is_ok() && read(bus).is_some_and(|v| v == seconds || v == seconds + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    const LEAP: [u8; 9] = [0, 0x02, 0x59, 0x59, 0x23, 0x29, 4, 2, 0x24];
    struct Mock([u8; 9], usize, bool);

    impl Calendar for Mock {
        fn snapshot(&mut self) -> io::Result<[u8; 9]> {
            Ok(self.0)
        }
        fn write_calendar(&mut self, fields: [u8; 7]) -> io::Result<()> {
            self.1 += 1;
            if !self.2 {
                self.0[2..].copy_from_slice(&fields);
            }
            Ok(())
        }
    }

    #[test]
    fn utc_across_leap_day_rejects_bad_calendar_or_low_voltage() {
        assert_eq!(read(&mut Mock(LEAP, 0, false)), Some(1_709_251_199));
        assert_eq!(encode(1_709_251_200), Some([0, 0, 0, 1, 5, 3, 0x24]));
        assert_eq!(midnight(2099, 12, 31), Some(4_102_358_400));
        for (index, value) in [
            (0, 0x20),
            (2, 0x80),
            (2, 0x1a),
            (3, 0x60),
            (4, 0x24),
            (5, 0x30),
            (6, 7),
            (7, 0x82),
            (8, 0x25),
        ] {
            let mut invalid = LEAP;
            invalid[index] = value;
            assert_eq!(read(&mut Mock(invalid, 0, false)), None);
        }
    }

    #[test]
    fn clock_must_tick_and_not_predate_the_firmware() {
        let now = 1_709_251_199;
        let check = |after, date: &[u8]| ticking(now, after, Duration::from_millis(2100), date);
        assert_eq!(check(now + 2, b"2024-03-01"), Some(now + 2));
        assert_eq!(check(now + 3, b"2024-03-01"), Some(now + 3));
        for after in [now - 1, now, now + 4] {
            assert_eq!(check(after, b"2024-02-29"), None);
        }
        assert_eq!(check(now + 2, b"2024-03-02"), None);
        assert_eq!(check(now + 2, b""), None);
    }

    #[test]
    fn blank_calendar_can_start_from_sinopia_network_time_and_survive_reboot() {
        let mut chip = Mock([0; 9], 0, false);
        chip.0[1] = 0x02;
        chip.0[2] = 0x80;
        assert_eq!(read(&mut chip), None);
        for time in [1_704_067_200, 1_709_251_199, 2_085_978_496, 4_102_444_799] {
            assert!(store(&mut chip, time));
            assert_eq!(chip.0[..2], [0, 2]);
            let mut rebooted = Mock(chip.0, 0, false);
            assert_eq!(read(&mut rebooted), Some(time));
            assert_eq!(rebooted.1, 0);
        }
        assert!(!store(&mut chip, 0));
        chip.0[0] = 0x20;
        assert!(!store(&mut chip, 1_800_000_000));
        assert_eq!(chip.1, 4);
        chip.0[0] = 0;
        chip.2 = true;
        assert!(!store(&mut chip, 1_800_000_000));
    }
}
