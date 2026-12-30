use super::{Books, Frame, Key, Panel, Period, Result, Tab, duration};
use alloc::{format, string::ToString};
use sinopia_core::controls::bookshelf::Labels;
impl Panel {
    pub(in crate::x4::daily) fn draw(&self, frame: &mut Frame) -> Result<()> {
        frame.clear();
        let mut p = Paint {
            frame,
            serif: Labels::new(sinopia_fonts::SERIF)?,
            sans: Labels::new(sinopia_fonts::SANS)?,
            focus: self.focus,
        };
        p.button(Key::Back, 12, 12, 112, 56, "‹ Back");
        p.serif
            .line(p.frame, 40., "Reading stats", 146..462, 40, false);
        if let Some(Key::Book(i)) = self.selected {
            let b = self.books.as_ref().ok_or("missing books")?;
            let window = b.window.as_ref().ok_or("missing shelf")?;
            let book = &window.shelf.books()[i];
            let row = &window.rows[i];
            p.serif.line(p.frame, 37., &book.title, 26..454, 160, true);
            p.sans.line(p.frame, 27., &book.author, 26..454, 210, true);
            p.metrics(&row.time, "Page turns", &row.turns, 300);
            p.row("Sessions", &row.sessions, 460);
            p.row("Avg. session", &row.average, 525);
            return Ok(());
        }
        if let Some(Key::Day(i)) = self.selected {
            let period = self.period.as_ref().ok_or("missing period")?;
            let day = period.days[i];
            let stats = period.summary();
            let title = if self.tab == Tab::Month {
                format!("{} · {}", period.title, i + 1)
            } else {
                format!("{} · {}", period.title, WEEK[i])
            };
            p.serif.line(p.frame, 37., &title, 26..454, 180, true);
            p.metrics(
                &duration(day.active_ms),
                "Page turns",
                &day.turns.to_string(),
                300,
            );
            let width = stats.bar(day.active_ms, 432);
            p.bar(24, 431, 432, 2);
            p.bar(24, 425, width, 14);
            p.row("Busiest day", &duration(stats.peak_ms), 513);
            p.row(
                "Avg. read day",
                &stats
                    .average_reading_day_ms()
                    .map_or_else(|| "—".into(), duration),
                575,
            );
            p.sans
                .line(p.frame, 23., "Within this period · UTC", 24..456, 664, true);
            return Ok(());
        }
        for (i, (tab, name)) in [
            (Tab::Week, "Week"),
            (Tab::Month, "Month"),
            (Tab::Books, "Books"),
        ]
        .into_iter()
        .enumerate()
        {
            let x = 24 + i * 144;
            p.button(Key::Tab(tab), x, 88, 144, 60, name);
            if self.tab == tab {
                p.bar(x + 4, 140, 136, 6);
            }
        }
        let y = if self.tab == Tab::Books { 620 } else { 159 };
        if self.earlier() {
            p.button(Key::Prev, 24, y, 82, 58, "‹");
        }
        if self.later() {
            p.button(Key::Next, 374, y, 82, 58, "›");
        }
        if let Some(b) = &self.books {
            p.books(b);
        } else if let Some(period) = &self.period {
            p.calendar(period, self.tab);
        } else {
            p.sans.line(
                p.frame,
                29.,
                if self.date.is_none() {
                    "Date unavailable"
                } else {
                    "History unavailable"
                },
                26..454,
                385,
                true,
            );
        }
        Ok(())
    }
}

use sinopia_device::activity::calendar::WEEKDAYS as WEEK;

struct Paint<'a> {
    frame: &'a mut Frame,
    serif: Labels<'static>,
    sans: Labels<'static>,
    focus: Option<Key>,
}

impl Paint<'_> {
    fn bar(&mut self, x: usize, y: usize, w: usize, h: usize) {
        for j in y..y + h {
            for i in x..x + w {
                self.frame.set_gray(i, j, 0);
            }
        }
    }
    fn outline(&mut self, x: usize, y: usize, w: usize, h: usize) {
        for i in [x, x + w - 2] {
            self.bar(i, y, 2, h);
        }
        for j in [y, y + h - 2] {
            self.bar(x, j, w, 2);
        }
    }
    fn button(&mut self, key: Key, x: usize, y: usize, w: usize, h: usize, label: &str) {
        self.outline(x, y, w, h);
        if self.focus == Some(key) {
            self.outline(x + 4, y + 4, w - 8, h - 8);
        }
        self.sans
            .line(self.frame, 29., label, x + 5..x + w - 5, y + h / 2, true);
    }
    fn metrics(&mut self, time: &str, label: &str, value: &str, top: usize) {
        for (x, name, v) in [(24, "Reading time", time), (240, label, value)] {
            self.sans
                .line(self.frame, 25., name, x..x + 216, top + 14, true);
            self.serif
                .line(self.frame, 42., v, x..x + 216, top + 60, true);
        }
        self.bar(239, top, 2, 82);
    }
    fn row(&mut self, name: &str, value: &str, y: usize) {
        self.bar(24, y - 29, 432, 1);
        self.sans.line(self.frame, 26., name, 28..240, y, false);
        self.serif.line(self.frame, 32., value, 240..452, y, true);
    }
    fn books(&mut self, b: &Books) {
        self.serif
            .line(self.frame, 31., "All time", 26..454, 181, true);
        if let Some((t, n)) = &b.summary {
            self.metrics(t, "Page turns", n, 206);
        } else if b.scan.is_some() {
            self.button(Key::More, 24, 212, 432, 68, "Continue counting");
        } else {
            self.sans
                .line(self.frame, 26., "Totals unavailable", 26..454, 248, true);
        }
        let Some(window) = &b.window else {
            self.sans
                .line(self.frame, 29., "Library unavailable", 24..456, 451, true);
            return;
        };
        let shelf = &window.shelf;
        if shelf.books().is_empty() {
            self.sans
                .line(self.frame, 29., "No books", 24..456, 451, true);
            return;
        }
        for (i, (book, row)) in shelf.books().iter().zip(&window.rows).enumerate() {
            let y = 300 + i * 105;
            self.bar(24, y, 432, 1);
            if self.focus == Some(Key::Book(i)) {
                self.outline(24, y, 432, 105);
            }
            self.serif.jacket(self.frame, 32, y + 9, &book.title);
            self.serif
                .line(self.frame, 31., &book.title, 104..418, y + 28, false);
            self.sans
                .line(self.frame, 23., &book.author, 104..276, y + 70, false);
            self.sans
                .line(self.frame, 23., &row.time, 278..422, y + 70, true);
            self.sans.line(self.frame, 34., "›", 424..452, y + 52, true);
        }
        self.bar(24, 615, 432, 1);
        let page = shelf.page_number();
        let text = shelf
            .page_count()
            .map_or_else(|| format!("Page {page}"), |n| format!("{page} / {n}"));
        self.sans.line(self.frame, 26., &text, 110..370, 649, true);
    }
    fn calendar(&mut self, p: &Period, tab: Tab) {
        self.serif
            .line(self.frame, 31., &p.title, 110..370, 188, true);
        let stats = p.summary();
        let days = stats.days_read;
        self.metrics(
            &duration(stats.active_ms),
            "Days read",
            &format!("{days} / {}", p.days.len()),
            228,
        );
        if days == 0 {
            self.sans
                .line(self.frame, 28., "No dated reading", 24..456, 443, true);
            return;
        }
        if tab == Tab::Week {
            for (i, day) in p.days.iter().enumerate() {
                let x = 24 + i * 62;
                let h = stats.bar(day.active_ms, 114);
                let label = day.bar_label();
                if day.read() {
                    self.bar(x + 14, 482 - h.max(3), 32, h.max(3));
                    self.sans
                        .line(self.frame, 20., &label, x..x + 60, 462 - h, true);
                }
                self.sans
                    .line(self.frame, 23., WEEK[i], x..x + 60, 509, true);
                if p.today == Some(i) {
                    self.bar(x + 9, 525, 42, 3);
                }
                if self.focus == Some(Key::Day(i)) {
                    self.outline(x, 337, 60, 194);
                }
            }
            self.row(
                "Avg. read day",
                &stats
                    .average_reading_day_ms()
                    .map_or_else(|| "—".into(), duration),
                576,
            );
        } else {
            for (i, name) in WEEK.iter().enumerate() {
                let x = 24 + i * 62;
                self.sans.line(self.frame, 21., name, x..x + 60, 344, true);
            }
            for (i, day) in p.days.iter().enumerate() {
                let cell = p.weekday + i;
                let x = 24 + (cell % 7) * 62;
                let y = 366 + (cell / 7) * 40;
                self.sans.line(
                    self.frame,
                    24.,
                    &(i + 1).to_string(),
                    x..x + 60,
                    y + 18,
                    true,
                );
                if day.read() {
                    let width = stats.bar(day.active_ms, 40).max(6);
                    self.bar(x + (60 - width) / 2, y + 32, width, 4);
                }
                if p.today == Some(i) {
                    self.outline(x + 6, y, 48, 39);
                }
                if self.focus == Some(Key::Day(i)) {
                    self.outline(x, y, 60, 40);
                }
            }
        }
        self.row("Page turns", &stats.turns.to_string(), 645);
        self.row("Best streak", &stats.streak_label(), 708);
        self.sans.line(
            self.frame,
            22.,
            "Select a day for details · UTC",
            20..460,
            766,
            true,
        );
    }
}
