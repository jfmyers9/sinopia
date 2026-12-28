//! Dated history for one opening. The session owns idle and visibility
//! policy. Wall time labels a page and never determines its duration.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageInterval {
    /// UTC seconds at presentation of the previous page.
    pub start: u32,
    pub seconds: u16,
    pub permille: u16,
}

#[derive(Default)]
pub struct PageTimer {
    previous: Option<(u32, u16)>,
    remainder: u64,
}

impl PageTimer {
    /// Start a new timer per book opening. Supply the newly displayed
    /// fraction and only the credit earned since the last event.
    pub fn record(
        &mut self,
        utc: Option<u32>,
        permille: u16,
        active_ms: u64,
    ) -> Option<PageInterval> {
        let next = utc.filter(|_| permille <= 1000).map(|at| (at, permille));
        let (start, permille) = core::mem::replace(&mut self.previous, next)?;
        if utc? < start || active_ms > 300_000 {
            return None;
        }
        let total = active_ms + self.remainder;
        self.remainder = total % 1000;
        let seconds = (total / 1000) as u16;
        (seconds > 0).then_some(PageInterval {
            start,
            seconds,
            permille,
        })
    }
}

#[test]
fn only_dated_credited_intervals_keep_the_preceding_page() {
    let mut timer = PageTimer::default();
    assert_eq!(timer.record(None, 50, 0), None);
    assert_eq!(timer.record(Some(1000), 80, 15_000), None);
    assert_eq!(
        timer.record(Some(1900), 180, 300_000),
        Some(PageInterval {
            start: 1000,
            seconds: 300,
            permille: 80
        })
    );
    assert_eq!(timer.record(Some(2500), 190, 0), None);
    assert_eq!(
        timer.record(Some(2520), 200, 20_750),
        Some(PageInterval {
            start: 2500,
            seconds: 20,
            permille: 190
        })
    );
    assert_eq!(timer.record(Some(2521), 210, 250).unwrap().seconds, 1);
    assert_eq!(timer.record(Some(2000), 210, 1000), None);
}
