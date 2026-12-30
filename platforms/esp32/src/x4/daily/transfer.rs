//! A comparison offers directions, never an immediate write. The host owns
//! the exact review and must recheck both saves before acting on Confirm.
use super::review::screen::{Screen, Target, portrait};
use super::{Button, Event, Frame, Gesture, Outcome, Result, Transfer};
use alloc::format;
use sinopia_core::{Input, ReadingPosition, TextReader, controls::bookshelf::Labels};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum Action {
    None,
    Redraw,
    Keep,
    Confirm(Transfer),
}

#[derive(Clone, Copy)]
enum Stage {
    Compare,
    Confirm(Transfer),
    Done,
}

pub(super) struct Menu {
    result: Outcome,
    upload: Transfer,
    reader: Option<Point>,
    server: Option<Point>,
    stage: Stage,
    focus: usize,
    presented: bool,
}

#[derive(Clone, Copy)]
struct Point {
    percent: u8,
    chapter: u32,
}

/// Estimate both page starts on the same scale, using only the in-memory
/// spine. No chapter decompression, excerpt allocation or network access.
/// Rounding never decides direction or authorizes a transfer.
fn point(reader: &TextReader<'_>, position: ReadingPosition) -> Option<Point> {
    let chapter = position.chapter?;
    let spine = reader.publication()?.spine();
    let here = spine.get(chapter as usize)?;
    let total = spine
        .iter()
        .try_fold(0u64, |n, s| n.checked_add(s.expanded()))?;
    let before: u64 = spine[..chapter as usize].iter().map(|s| s.expanded()).sum();
    let at = before + position.byte_offset.min(here.expanded());
    let percent = at.checked_mul(1000)?.checked_div(total)?;
    Some(Point {
        percent: ((percent + 5) / 10).min(99) as u8,
        chapter: chapter + 1,
    })
}

impl Menu {
    pub(super) fn new(result: Outcome, upload: Transfer) -> Self {
        Self {
            result,
            upload,
            reader: None,
            server: None,
            stage: Stage::Compare,
            focus: 0,
            presented: false,
        }
    }

    pub(super) fn with_positions(
        mut self,
        book: &TextReader<'_>,
        reader: Option<ReadingPosition>,
        server: Option<ReadingPosition>,
    ) -> Self {
        self.reader = reader.and_then(|p| point(book, p));
        if self.result != Outcome::Missing {
            self.server = server.and_then(|p| point(book, p));
        }
        self
    }

    fn targets(&self) -> &'static [Target] {
        use Target::*;
        match self.stage {
            Stage::Done => &[],
            Stage::Confirm(_) => &[Cancel, Confirm],
            Stage::Compare => match (self.result, self.upload) {
                (Outcome::Ahead | Outcome::Behind, Transfer::Publish | Transfer::SetNow) => {
                    &[Cancel, Server, Reader]
                }
                (Outcome::Missing, Transfer::Publish | Transfer::SetNow) => &[Cancel, First],
                _ => &[Cancel],
            },
        }
    }

    fn positions(&self, page: &mut Screen<'_>, selected: Option<Target>) -> Result<()> {
        let font = Labels::new(sinopia_fonts::SANS)?;
        let numbers = Labels::new(crate::x4::UI_FONT)?;
        let tied = matches!((self.reader,self.server), (Some(a),Some(b)) if a.percent==b.percent);
        let confirming = selected.is_none();
        let restore = matches!(self.stage, Stage::Confirm(Transfer::Restore));
        let forward = (self.result == Outcome::Ahead) == restore;
        for (target, position) in [(Target::Reader, self.reader), (Target::Server, self.server)] {
            let (l, r) = target.choice().unwrap();
            let first = target == Target::Reader;
            if self.result == Outcome::Missing {
                if !first {
                    continue;
                }
                let value = position.map(|p| format!("{}%", p.percent));
                numbers.line(
                    page.frame,
                    68.,
                    value.as_deref().unwrap_or("—"),
                    24..456,
                    202,
                    true,
                );
                if confirming {
                    continue;
                }
                // The first upload is a single choice centered over both columns.
                page.button(
                    Target::First,
                    "Save to server",
                    selected == Some(Target::First),
                )?;
                continue;
            }
            if confirming {
                let label = if !tied {
                    if first { "From" } else { "To" }
                } else if first == forward {
                    "Earlier"
                } else {
                    "Later"
                };
                font.line(page.frame, 30., label, l..r, 147, true);
            }
            let p = if confirming && !restore {
                if first { self.server } else { self.reader }
            } else {
                position
            };
            let value = p.map(|p| format!("{}%", p.percent));
            let y = if confirming {
                210
            } else if tied {
                323
            } else {
                337
            };
            numbers.line(
                page.frame,
                68.,
                value.as_deref().unwrap_or("—"),
                l..r,
                y,
                true,
            );
            if let Some(p) = p
                && tied
            {
                font.line(
                    page.frame,
                    23.,
                    &format!("Ch. {}", p.chapter),
                    l..r,
                    y + 47,
                    true,
                );
            }
            if confirming {
                continue;
            }
            if let Some(point) = p {
                let width = r - l;
                page.bar(l, 488, width, 2);
                page.bar(l, 484, width * usize::from(point.percent) / 100, 10);
            }
            for x in [l, r - 2] {
                page.bar(x, 276, 2, 176);
            }
            for y in [276, 450] {
                page.bar(l, y, r - l, 2);
            }
            font.line(
                page.frame,
                32.,
                if first { "Use reader" } else { "Use server" },
                l + 4..r - 4,
                411,
                true,
            );
            if selected == Some(target) {
                for row in page.frame.rows_mut().skip(276).take(176) {
                    for x in l..r {
                        row[x / 8] ^= 0x80 >> (x % 8);
                    }
                }
            }
        }
        if confirming && self.result != Outcome::Missing {
            page.bar(225, 209, 30, 3);
            for i in 0..12 {
                page.bar(253 - i, 209 + i, 3, 3);
                page.bar(253 - i, 209 - i, 3, 3);
            }
        }
        Ok(())
    }

    fn compare(&self, frame: &mut Frame) -> Result<()> {
        let title = match self.result {
            Outcome::Missing => "No server save",
            Outcome::Ahead => "Server is ahead",
            Outcome::Behind => "Reader is ahead",
            _ => "KOReader Sync",
        };
        let mut page = Screen::new(frame, title)?;
        let selected = self.targets()[self.focus];
        if self.targets().len() == 1 {
            page.center(320, 28, "Check progress again.")?;
        } else {
            if self.result != Outcome::Missing {
                page.center(168, 30, "Choose a position to keep")?;
                page.center(563, 24, "Percentages are approximate.")?;
                page.center(609, 24, "Confirm on the next screen.")?;
            }
            self.positions(&mut page, Some(selected))?;
        }
        page.button(Target::Cancel, "Cancel", selected == Target::Cancel)
    }

    fn confirm(&self, frame: &mut Frame, action: Transfer) -> Result<()> {
        let restore = action == Transfer::Restore;
        let mut page = Screen::new(
            frame,
            if restore {
                "Update reader?"
            } else {
                "Update server?"
            },
        )?;
        self.positions(&mut page, None)?;
        let (effect, button) = match (restore, self.result) {
            (true, Outcome::Behind) => ("Move this reader back.", "Update reader"),
            (true, _) => ("Move this reader forward.", "Update reader"),
            (false, Outcome::Missing) => ("Create a server save.", "Save to server"),
            (false, Outcome::Ahead) => ("Move the server save back.", "Update server"),
            (false, _) => ("Move the server save forward.", "Update server"),
        };
        page.center(364, 27, effect)?;
        page.button(Target::Confirm, button, self.focus == 1)?;
        page.button(Target::Cancel, "Cancel", self.focus == 0)
    }

    pub(super) fn present(
        &mut self,
        frame: &mut Frame,
        present: impl FnOnce(&Frame) -> std::io::Result<()>,
    ) -> Result<()> {
        // A rendered prompt may never have reached the physical display.
        self.presented = false;
        match self.stage {
            Stage::Compare => self.compare(frame)?,
            Stage::Confirm(action) => self.confirm(frame, action)?,
            Stage::Done => return Err("Review already closed".into()),
        }
        present(frame)?;
        self.presented = true;
        Ok(())
    }

    pub(super) fn input(&mut self, frame: &Frame, event: Event) -> Action {
        if event == Event::Button(Button::HoldMiddle) {
            self.presented = false;
            self.stage = Stage::Done;
            return Action::Keep;
        }
        if !self.presented || !portrait(frame) {
            return Action::None;
        }
        let targets = self.targets();
        let target = match event {
            Event::Button(Button::Page(key)) => {
                let next = match key {
                    Input::Previous => self.focus.saturating_sub(1),
                    Input::Next => (self.focus + 1).min(targets.len() - 1),
                };
                if self.focus == next {
                    return Action::None;
                }
                self.focus = next;
                self.presented = false;
                return Action::Redraw;
            }
            Event::Button(Button::Middle) => targets[self.focus],
            Event::Touch(Gesture::Tap(x, y)) => {
                let Some(&target) = targets.iter().find(|t| t.contains(x, y)) else {
                    return Action::None;
                };
                target
            }
            _ => return Action::None,
        };
        self.presented = false;
        match (self.stage, target) {
            (_, Target::Cancel) => {
                self.stage = Stage::Done;
                Action::Keep
            }
            (Stage::Confirm(action), Target::Confirm) => {
                self.stage = Stage::Done;
                Action::Confirm(action)
            }
            (Stage::Compare, Target::Reader | Target::Server | Target::First) => {
                self.stage = Stage::Confirm(if target != Target::Server {
                    self.upload
                } else {
                    Transfer::Restore
                });
                self.focus = 0;
                Action::Redraw
            }
            _ => Action::None,
        }
    }
}

#[cfg(test)]
mod tests;
