//! Calendar reads are bounded by the period (at most 31 small records).
//! Books reads one three-title Library window. Advancing the combined
//! history consumes 16 directory entries per press. Back drops both cursors.
use super::{Button, Display, Event, Frame, Gesture, Host, Reader, Result, View};
use crate::sdcard::Session;
use alloc::{
    boxed::Box,
    string::{String, ToString},
};
use sinopia_core::Input;
use sinopia_device::{
    activity::{
        BookWindow,
        calendar::{self, Period},
        duration,
    },
    overview::OverviewScan,
};

use std::{io, path::Path};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Week,
    Month,
    Books,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    Tab(Tab),
    Prev,
    Next,
    Book(usize),
    Day(usize),
    More,
    Back,
}

#[derive(Default)]
struct Books {
    window: Option<BookWindow<3>>,
    scan: Option<OverviewScan>,
    summary: Option<(String, String)>,
}

impl Books {
    fn advance(&mut self) {
        let Some(scan) = &mut self.scan else { return };
        match scan.advance(16) {
            Ok(false) => return,
            Ok(true) if scan.skipped() == 0 && scan.overview().books != 0 => {
                let t = &scan.overview().totals;
                self.summary = Some((duration(t.active_ms), t.turns.to_string()));
            }
            Ok(true) if scan.skipped() == 0 => {
                self.summary = Some(("No history".into(), "—".into()))
            }
            _ => {}
        }
        self.scan = None;
    }
}

pub(super) struct Panel {
    tab: Tab,
    date: Option<u32>,
    offset: usize,
    period: Option<Period>,
    books: Option<Box<Books>>,
    focus: Option<Key>,
    selected: Option<Key>,
}

impl Panel {
    fn new(root: &Path) -> Self {
        let date = calendar::today();
        Self {
            tab: Tab::Week,
            date,
            offset: 0,
            period: date.and_then(|d| Period::load(root, d, false, 0).ok().flatten()),
            books: None,
            focus: None,
            selected: None,
        }
    }

    fn earlier(&self) -> bool {
        if let Some(b) = &self.books {
            return b.window.as_ref().is_some_and(|s| s.shelf.page_number() > 1);
        }
        self.date
            .is_some_and(|date| Period::can_go_back(date, self.tab == Tab::Month, self.offset))
    }

    fn later(&self) -> bool {
        if let Some(b) = &self.books {
            return b.window.as_ref().is_some_and(|s| s.shelf.has_next_page());
        }
        self.offset > 0
    }

    fn keys(&self) -> impl Iterator<Item = Key> + '_ {
        [
            Key::Tab(Tab::Week),
            Key::Tab(Tab::Month),
            Key::Tab(Tab::Books),
        ]
        .into_iter()
        .chain(self.earlier().then_some(Key::Prev))
        .chain(self.later().then_some(Key::Next))
        .chain(
            self.books
                .as_ref()
                .is_some_and(|b| b.scan.is_some())
                .then_some(Key::More),
        )
        .chain(
            (0..self
                .books
                .as_ref()
                .and_then(|b| b.window.as_ref())
                .map_or(0, |w| w.rows.len()))
                .map(Key::Book),
        )
        .chain(self.period.iter().flat_map(|p| {
            p.days
                .iter()
                .enumerate()
                .filter_map(|(i, d)| d.read().then_some(Key::Day(i)))
        }))
        .chain([Key::Back])
    }

    fn hit(&self, x: usize, y: usize) -> Option<Key> {
        if (12..124).contains(&x) && (12..68).contains(&y) {
            return Some(Key::Back);
        }
        if self.selected.is_some() || !(24..456).contains(&x) {
            return None;
        }
        if (88..148).contains(&y) {
            return Some(Key::Tab(
                [Tab::Week, Tab::Month, Tab::Books][(x - 24) / 144],
            ));
        }
        if let Some(b) = &self.books {
            if (300..615).contains(&y) {
                let index = (y - 300) / 105;
                return (index < b.window.as_ref()?.rows.len()).then_some(Key::Book(index));
            }
            if (212..280).contains(&y) && b.scan.is_some() {
                return Some(Key::More);
            }
            if !(620..678).contains(&y) {
                return None;
            }
        } else if !(159..217).contains(&y) {
            let period = self.period.as_ref()?;
            let col = (x - 24) / 62;
            let index = match self.tab {
                Tab::Week if (337..526).contains(&y) => col,
                Tab::Month if (366..606).contains(&y) => {
                    (((y - 366) / 40) * 7 + col).checked_sub(period.weekday)?
                }
                _ => return None,
            };
            return period
                .days
                .get(index)
                .is_some_and(|d| d.read())
                .then_some(Key::Day(index));
        }
        if x < 106 && self.earlier() {
            Some(Key::Prev)
        } else if x >= 374 && self.later() {
            Some(Key::Next)
        } else {
            None
        }
    }

    fn input(&mut self, event: Event, session: &Session<'_>, root: &Path) -> Option<bool> {
        let key = match event {
            Event::Touch(Gesture::Tap(x, y)) => self.hit(x.into(), y.into())?,
            Event::Button(Button::HoldMiddle) => Key::Back,
            Event::Button(Button::Middle) => self.focus.unwrap_or(Key::Back),
            Event::Button(Button::Page(dir)) if self.selected.is_none() => {
                let key = self.focus.unwrap_or(Key::Tab(self.tab));
                let i = self.keys().position(|k| k == key).unwrap_or_default();
                let n = self.keys().count();
                let next = self.keys().nth(match dir {
                    Input::Previous => (i + n - 1) % n,
                    Input::Next => (i + 1) % n,
                });
                self.focus = next;
                return Some(false);
            }
            _ => return None,
        };
        self.focus = None;
        match key {
            Key::Back => return Some(self.selected.take().is_none()),
            Key::Tab(tab) => {
                if tab == self.tab && self.offset == 0 {
                    return Some(false);
                }
                self.tab = tab;
                self.offset = 0;
                self.period = None;
                self.books = None;
                if tab == Tab::Books {
                    let mut b = Box::new(Books {
                        window: session
                            .statistics_books()
                            .and_then(|shelf| BookWindow::new(root, shelf))
                            .ok(),
                        scan: OverviewScan::open(root).ok(),
                        ..Default::default()
                    });
                    b.advance();

                    self.books = Some(b);
                } else if let Some(date) = self.date {
                    self.period = Period::load(root, date, tab == Tab::Month, 0)
                        .ok()
                        .flatten();
                }
            }
            Key::Prev | Key::Next => {
                if let Some(b) = &mut self.books {
                    let window = b.window.as_mut()?;
                    let dir = if key == Key::Next {
                        Input::Next
                    } else {
                        Input::Previous
                    };
                    if !window.turn(root, dir).ok()? {
                        return None;
                    }
                } else {
                    let offset = if key == Key::Prev {
                        self.offset + 1
                    } else {
                        self.offset.checked_sub(1)?
                    };
                    let period =
                        Period::load(root, self.date?, self.tab == Tab::Month, offset).ok()??;
                    self.period = Some(period);
                    self.offset = offset;
                }
            }
            Key::Book(_) | Key::Day(_) => self.selected = Some(key),
            Key::More => self.books.as_mut()?.advance(),
        }
        Some(false)
    }
}

mod draw;

impl Reader<'_> {
    pub(super) fn statistics(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
    ) -> Result<bool> {
        let view = Panel::new(&self.root.join("Sinopia"));
        self.show(panel, host, View::Statistics(Box::new(view)))
    }

    pub(super) fn statistics_input(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        event: Event,
    ) -> Result<bool> {
        let Some(View::Statistics(view)) = self.overlay.as_mut().map(|o| &mut o.view) else {
            return Ok(false);
        };
        match view.input(event, self.app.session(), &self.root.join("Sinopia")) {
            None => Ok(false),
            Some(true) => self.close(panel, host),
            Some(false) => self.redraw(panel),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::PixelFormat;
    use std::{env, fs};

    #[test]
    fn week_month_books_and_detail_keep_cursor_and_leave_undated_history_alone() {
        let root = env::temp_dir().join(alloc::format!("sinopia-x4-stats-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for n in 0..5 {
            fs::write(
                root.join(alloc::format!("sample{n}.epub")),
                include_bytes!("../../../../../examples/the-tide-clock.epub"),
            )
            .unwrap();
        }
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let session = Session::mounted(&root, &frame, || unreachable!()).unwrap();
        let state = root.join("Sinopia");
        let mut p = Panel::new(&state);
        assert!(p.hit(220, 724).is_none());
        assert_eq!(p.tab, Tab::Week);
        // Exercise a known week even on hosts without a wall clock.
        let mut days = alloc::vec![calendar::Day::default();7];
        days[1] = calendar::Day {
            active_ms: 60_000,
            turns: 4,
        };
        p.period = Some(Period {
            title: "Jan 1 – Jan 7".into(),
            weekday: 0,
            days,
            today: Some(3),
        });
        p.draw(&mut frame).unwrap();
        let tap = |x, y| Event::Touch(Gesture::Tap(x, y));
        assert_eq!(p.input(tap(51, 420), &session, &state), None);
        assert_eq!(p.input(tap(118, 420), &session, &state), Some(false));
        assert!(p.selected == Some(Key::Day(1)));
        p.draw(&mut frame).unwrap();
        assert_eq!(
            p.input(Event::Button(Button::HoldMiddle), &session, &state),
            Some(false)
        );
        assert!(p.selected.is_none());
        assert_eq!(p.input(tap(240, 112), &session, &state), Some(false));
        assert_eq!(p.tab, Tab::Month);
        p.draw(&mut frame).unwrap();
        p.input(tap(392, 112), &session, &state);
        assert_eq!(p.tab, Tab::Books);
        assert_eq!(
            p.books
                .as_ref()
                .unwrap()
                .window
                .as_ref()
                .unwrap()
                .rows
                .len(),
            3
        );
        p.input(tap(423, 649), &session, &state);
        assert_eq!(
            p.books
                .as_ref()
                .unwrap()
                .window
                .as_ref()
                .unwrap()
                .rows
                .len(),
            2
        );
        assert!(p.hit(42, 567).is_none());
        p.input(tap(229, 461), &session, &state);
        assert!(p.selected == Some(Key::Book(1)));
        p.draw(&mut frame).unwrap();
        assert_eq!(p.input(tap(30, 40), &session, &state), Some(false));
        assert_eq!(
            p.books
                .as_ref()
                .unwrap()
                .window
                .as_ref()
                .unwrap()
                .shelf
                .page_number(),
            2
        );
        assert_eq!(p.input(tap(30, 40), &session, &state), Some(true));
        assert!(!state.exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
