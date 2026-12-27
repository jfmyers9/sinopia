use super::{Canvas, Path, Rect, activity};
use activity::calendar::{Period, today};

pub(super) struct Calendar {
    period: Option<Period>,
    offset: usize,
    selected: Option<usize>,
}

const MONTH: Rect = Rect(782, 331, 354, 95);
const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
fn cell(i: usize) -> Rect {
    Rect(60 + i % 7 * 154, 558 + i / 7 * 110, 148, 104)
}

impl Calendar {
    pub fn new(root: &Path, offset: usize) -> Self {
        let period = today().and_then(|day| Period::load(root, day, true, offset).ok().flatten());
        let selected = period
            .as_ref()
            .and_then(|p| p.today.or_else(|| p.days.iter().rposition(|d| d.read())));
        Self {
            period,
            selected,
            offset,
        }
    }
    pub fn tap(&mut self, root: &Path, x: usize, y: usize) -> bool {
        if MONTH.contains(x, y) {
            *self = Self::new(root, 1 - self.offset);
            return true;
        }
        if let Some(p) = &self.period
            && let Some(i) = (0..p.days.len()).find(|i| cell(i + p.weekday).contains(x, y))
            && p.today.is_none_or(|t| i <= t)
        {
            self.selected = Some(i);
            return true;
        }
        false
    }
    pub fn draw(&self, c: &mut Canvas) {
        c.button(
            MONTH,
            if self.offset == 0 {
                "Previous month"
            } else {
                "This month"
            },
            false,
        );
        let Some(p) = &self.period else {
            c.label(39, "Calendar unavailable", 60..757, 377, false);
            return;
        };
        c.title(60, &p.title, 60..753, 375, false);
        for (i, label) in DAYS.iter().enumerate() {
            let Rect(x, _, w, _) = cell(i);
            c.label(32, label, x..x + w, 504, true);
        }
        for (i, d) in p.days.iter().enumerate() {
            let r = cell(i + p.weekday);
            let Rect(x, y, w, h) = r;
            c.label(41, &alloc::format!("{}", i + 1), x..x + w, y + 43, true);
            if d.read() {
                c.fill(Rect(x + 51, y + 80, 46, 8), 0);
            }
            if Some(i) == self.selected {
                c.invert(r);
            } else if p.today == Some(i) {
                c.outline(r, 3);
            } else if p.today.is_some_and(|t| i > t) {
                c.fill(r, 239);
                c.label(32, &alloc::format!("{}", i + 1), x..x + w, y + 43, true);
            } else {
                c.fill(Rect(x, y + h - 2, w, 2), 170);
            }
        }
        if let Some(i) = self.selected {
            let day = p.days[i];
            c.label(
                38,
                &alloc::format!(
                    "{} {} UTC    ·    {}    ·    {} {}",
                    i + 1,
                    p.title,
                    activity::duration(day.active_ms),
                    day.turns,
                    if day.turns == 1 {
                        "page turn"
                    } else {
                        "page turns"
                    }
                ),
                60..1140,
                1300,
                true,
            );
        }
        c.label(
            32,
            "Underlined dates have saved reading activity.",
            60..1140,
            1380,
            true,
        );
    }
}
