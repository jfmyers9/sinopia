//! Optional global, UTC reading calendar. Never assign dates to legacy totals.
//! One writer. Each of 64 ring slots has a primary, backup and staging record
//! of at most 54 bytes. The date is part of the checksum, so a rotated slot
//! cannot supply an earlier month's activity. A period reads at most 31 slots.
use crate::history::{Activity, checksum};
use sinopia_core::controls::Cause;
use sinopia_statistics::PeriodStats;
use sinopia_storage::fat;
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const DAYS: u32 = 64;
const FIRST: u32 = 19723; // Jan 1 2024
const END: u32 = 47482; // Jan 1 2100

/// UTC day since the Unix epoch. A board without a valid clock remains undated.
pub fn today() -> Option<u32> {
    let day = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() / 86400;
    u32::try_from(day).ok().filter(|n| (FIRST..END).contains(n))
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Day {
    pub active_ms: u64,
    pub turns: u64,
}

impl Day {
    pub fn bar_label(self) -> String {
        PeriodStats::bar_label(self.active_ms)
    }

    pub fn read(self) -> bool {
        self.active_ms != 0 || self.turns != 0
    }

    fn encode(self, date: u32) -> String {
        let data = format!("1 {date} {:x} {:x}", self.active_ms, self.turns);
        format!("{data} {:08x}\n", checksum(&data))
    }

    fn decode(text: &str) -> Option<(u32, Self)> {
        let (data, hash) = text.strip_suffix('\n')?.rsplit_once(' ')?;
        if hash.len() != 8 || checksum(data) != u32::from_str_radix(hash, 16).ok()? {
            return None;
        }
        let mut parts = data.strip_prefix("1 ")?.split(' ');
        let date: u32 = parts.next()?.parse().ok()?;
        let active_ms = u64::from_str_radix(parts.next()?, 16).ok()?;
        let turns = u64::from_str_radix(parts.next()?, 16).ok()?;
        (parts.next().is_none() && (FIRST..END).contains(&date))
            .then_some((date, Self { active_ms, turns }))
    }
}

fn path(dir: &Path, date: u32) -> PathBuf {
    dir.join(format!("{:02}.txt", date % DAYS))
}

fn load(file: &Path, date: u32) -> io::Result<Day> {
    match fat::load(file, Day::decode)? {
        Some((d, day)) if d == date => Ok(day),
        None if file.try_exists()? || file.with_extension("bak").try_exists()? => {
            Err(io::ErrorKind::InvalidData.into())
        }
        _ => Ok(Day::default()),
    }
}

pub(crate) struct Log {
    dir: PathBuf,
    // Last complete snapshot, including any still unpublished contribution.
    current: Option<(u32, Day)>,
    dirty: bool,
}

impl Log {
    pub(crate) fn new(root: &Path) -> Self {
        Self {
            dir: root.join("days"),
            current: None,
            dirty: false,
        }
    }

    // Charge each settled interval (capped by the reading session idle limit)
    // to the date of its acknowledgement. No extra SD writes on page turns.
    pub(crate) fn record(
        &mut self,
        date: Option<u32>,
        cause: Cause,
        before: Activity,
        after: Activity,
    ) {
        if let Some(date) = date
            && cause != Cause::Open
            && before != after
        {
            if !self.current.is_some_and(|(d, _)| d == date) {
                self.flush();
                if self.dirty {
                    return;
                }
                let Ok(day) = load(&path(&self.dir, date), date) else {
                    return;
                };
                self.current = Some((date, day));
            }
            if let Some((_, day)) = self.current.as_mut() {
                day.active_ms = day
                    .active_ms
                    .saturating_add(after.active_ms.saturating_sub(before.active_ms));
                day.turns = day
                    .turns
                    .saturating_add(after.turns.saturating_sub(before.turns));
                self.dirty = true;
            }
        }
        if matches!(
            cause,
            Cause::Hidden | Cause::Close | Cause::Suspend | Cause::Open
        ) {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if self.dirty
            && let Some((date, day)) = self.current
            && fs::create_dir_all(&self.dir).is_ok()
            && fat::save(&path(&self.dir, date), &day.encode(date), Day::decode).is_ok()
        {
            self.dirty = false;
        }
    }
}

/// A UTC week or month ending no later than the current week or month.
pub struct Period {
    pub title: String,
    /// Monday is 0.
    pub weekday: usize,
    pub days: Vec<Day>,
    pub today: Option<usize>,
}

fn month(date: u32) -> (u32, usize, usize, u32) {
    let mut start = FIRST;
    for year in 2024..2100 {
        for (m, n) in [
            31,
            if year % 4 == 0 { 29 } else { 28 },
            31,
            30,
            31,
            30,
            31,
            31,
            30,
            31,
            30,
            31,
        ]
        .into_iter()
        .enumerate()
        {
            if date < start + n {
                return (year, m, n as usize, start);
            }
            start += n;
        }
    }
    unreachable!("validated date");
}

pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// Read the dated totals that survive on a card, even on an old backup.
/// Each of 64 slots can have a backup from an earlier date. Ignore a
/// backup of the same day when the newer record is valid.
#[cfg(not(target_os = "espidf"))]
pub fn saved_days(root: &Path) -> io::Result<Vec<(String, Day)>> {
    let dir = root.join("days");
    let mut days = Vec::new();
    days.try_reserve_exact(2 * DAYS as usize)
        .map_err(io::Error::other)?;
    for slot in 0..DAYS {
        let file = path(&dir, slot);
        let mut seen = None;
        for candidate in [file.clone(), file.with_extension("bak")] {
            if let Some((date, day)) = fat::load(&candidate, Day::decode)?
                && date % DAYS == slot
                && seen != Some(date)
            {
                let (year, m, _, start) = month(date);
                days.push((format!("{year}-{:02}-{:02}", m + 1, date - start + 1), day));
                seen = Some(date);
            }
        }
    }
    days.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(days)
}

impl Period {
    pub fn summary(&self) -> PeriodStats {
        PeriodStats::from_days(self.days.iter().map(|d| (d.active_ms, d.turns)))
    }

    pub fn can_go_back(today: u32, monthly: bool, offset: usize) -> bool {
        (FIRST..END).contains(&today)
            && if monthly {
                offset == 0 && month(today).3 > FIRST
            } else {
                offset < 8 && today - (today + 3) % 7 >= FIRST + 7 * (offset as u32 + 1)
            }
    }

    /// Offset zero is current. At most the previous month or eight earlier
    /// weeks fit entirely within the ring. Missing history stays empty.
    pub fn load(root: &Path, today: u32, monthly: bool, offset: usize) -> io::Result<Option<Self>> {
        if !(FIRST..END).contains(&today)
            || (offset > 0 && !Self::can_go_back(today, monthly, offset - 1))
        {
            return Ok(None);
        }
        const NAMES: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let (first, len, title) = if monthly {
            let date = if offset == 0 {
                today
            } else {
                month(today).3 - 1
            };
            if date < FIRST {
                return Ok(None);
            }
            let (year, m, n, first) = month(date);
            (first, n, format!("{} {year}", NAMES[m]))
        } else {
            let first = today - (today + 3) % 7 - (offset as u32) * 7;
            if first < FIRST {
                return Ok(None);
            }
            let (_, m, _, start) = month(first);
            let (last, end) = if first + 6 >= END {
                (0, END)
            } else {
                let (_, m, _, s) = month(first + 6);
                (m, s)
            };
            (
                first,
                7,
                format!(
                    "{} {} – {} {}",
                    NAMES[m],
                    first - start + 1,
                    NAMES[last],
                    first + 7 - end
                ),
            )
        };
        let dir = root.join("days");
        let mut days = Vec::new();
        days.try_reserve_exact(len).map_err(io::Error::other)?;
        for i in 0..len {
            let date = first + i as u32;
            days.push(if date <= today {
                load(&path(&dir, date), date)?
            } else {
                Day::default()
            });
        }
        Ok(Some(Self {
            title,
            weekday: ((first + 3) % 7) as usize,
            days,
            today: (offset == 0).then_some((today - first) as usize),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_stays_inside_the_clock_and_history_window() {
        assert!(!Period::can_go_back(FIRST, false, 0));
        assert!(!Period::can_go_back(FIRST + 30, true, 0));
        assert!(Period::can_go_back(FIRST + 31, true, 0));
        assert!(!Period::can_go_back(FIRST + 90, true, 1));
        assert!(Period::can_go_back(FIRST + 56, false, 7));
        assert!(!Period::can_go_back(FIRST + 100, false, 8));
        assert!(!Period::can_go_back(END, false, 0));
    }

    #[test]
    fn dated_windows_do_not_backfill_and_survive_rotation() {
        let dir = std::env::temp_dir().join(format!("sinopia-cal-{}", std::process::id()));
        let mut log = Log::new(&dir);
        let empty = Activity::default();
        let turn = Activity {
            active_ms: 1500,
            turns: 1,
        };
        log.record(None, Cause::Turn, empty, turn);
        assert!(!dir.exists());
        let feb = FIRST + 31;
        log.record(Some(feb), Cause::Turn, empty, turn);
        log.record(Some(feb), Cause::Hidden, turn, turn);
        log.record(Some(feb), Cause::Hidden, turn, turn);
        let month = Period::load(&dir, feb + 29, true, 1).unwrap().unwrap();
        assert_eq!((month.weekday, month.days.len()), (3, 29));
        assert_eq!(
            month.days[0],
            Day {
                active_ms: 1500,
                turns: 1
            }
        );
        let week = Period::load(&dir, feb, false, 0).unwrap().unwrap();
        assert_eq!(week.today, Some(3));
        assert_eq!(week.days[3], month.days[0]);
        assert_eq!(week.summary(), month.summary());
        assert_eq!(week.summary().average_reading_day_ms(), Some(1500));
        log.record(Some(feb + DAYS), Cause::Suspend, empty, turn);
        assert!(!load(&path(&log.dir, feb), feb).unwrap().read());
        let recovered = saved_days(&dir).unwrap();
        assert_eq!(recovered.len(), 2);
        assert_eq!(recovered[0], ("2024-02-01".into(), month.days[0]));
        assert_eq!(recovered[1].0, "2024-04-05");
        log.record(Some(feb + DAYS), Cause::Close, empty, turn);
        let recovered = saved_days(&dir).unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].1.active_ms, 3000);
        let latest = Day {
            active_ms: u64::MAX,
            turns: u64::MAX,
        };
        assert_eq!(Day::decode(&latest.encode(feb)), Some((feb, latest)));
        fs::remove_dir_all(dir).unwrap();
    }
}
