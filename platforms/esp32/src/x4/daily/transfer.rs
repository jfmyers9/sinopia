//! A comparison offers directions, never an immediate write. The host owns
//! the exact review and must recheck both saves before acting on Confirm.
use super::review::screen::{Screen, Target, portrait};
use super::{Button, Event, Frame, Gesture, Outcome, Result, Transfer};
use alloc::string::String;
use sinopia_core::Input;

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
    reader: String,
    server: String,
    stage: Stage,
    focus: usize,
    presented: bool,
}

// Limit the input scan as well as the retained bytes. Drop directional
// overrides and collapse separators so book text cannot add UI lines.
fn excerpt(source: &str) -> String {
    const LIMIT: usize = 192;
    let mut text = String::new();
    if source.is_empty() || text.try_reserve_exact(LIMIT + '…'.len_utf8()).is_err() {
        return text;
    }
    let mut gap = false;
    for (at, ch) in source.char_indices() {
        if at + ch.len_utf8() > LIMIT {
            if !text.is_empty() {
                text.push('…');
            }
            break;
        }
        if ch.is_whitespace() {
            gap = !text.is_empty();
        } else if !ch.is_control()
            && !matches!(ch, '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' |
                '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        {
            if gap {
                text.push(' ');
            }
            gap = false;
            text.push(ch);
        }
    }
    text
}

impl Menu {
    pub(super) fn new(result: Outcome, upload: Transfer) -> Self {
        Self {
            result,
            upload,
            reader: String::new(),
            server: String::new(),
            stage: Stage::Compare,
            focus: 0,
            presented: false,
        }
    }

    pub(super) fn with_passages(mut self, reader: &str, server: Option<&str>) -> Self {
        self.presented = false;
        self.reader = excerpt(reader);
        if self.result != Outcome::Missing {
            self.server = excerpt(server.unwrap_or_default());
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
                (Outcome::Missing, Transfer::Publish | Transfer::SetNow) => &[Cancel, Reader],
                _ => &[Cancel],
            },
        }
    }

    fn compare(&self, frame: &mut Frame) -> Result<()> {
        let title = if self.result == Outcome::Missing {
            "KOReader Sync"
        } else {
            "Choose a position"
        };
        let mut page = Screen::new(frame, title)?;
        let selected = self.targets()[self.focus];
        if self.targets().len() == 1 {
            page.center(320, 28, "Check progress again.")?;
        } else {
            if self.result == Outcome::Missing {
                page.center(186, 31, "No server position yet")?;
                page.center(244, 24, "Save this reader’s position to sync")?;
                page.center(278, 24, "this book with other devices.")?;
            } else {
                let server = if self.result == Outcome::Ahead {
                    "The server is ahead"
                } else {
                    "Server"
                };
                page.center(126, 30, server)?;
                page.passage(211, &self.server)?;
                page.button(
                    Target::Server,
                    "Use server position",
                    selected == Target::Server,
                )?;
            }
            page.rule(388);
            let reader = if self.result == Outcome::Behind {
                "This reader is ahead"
            } else {
                "This reader"
            };
            page.center(434, 30, reader)?;
            page.passage(516, &self.reader)?;
            page.button(
                Target::Reader,
                "Use reader position",
                selected == Target::Reader,
            )?;
        }
        page.button(Target::Cancel, "Cancel", selected == Target::Cancel)
    }

    fn confirm(&self, frame: &mut Frame, action: Transfer) -> Result<()> {
        let restore = action == Transfer::Restore;
        let (title, source) = if restore {
            ("Use server position?", &self.server)
        } else {
            ("Use reader position?", &self.reader)
        };
        let (effect, button) = match (restore, self.result) {
            (true, Outcome::Behind) => ("This reader will move back.", "Replace reader position"),
            (true, _) => ("This reader will move forward.", "Replace reader position"),
            (false, Outcome::Missing) => ("Create a new server save.", "Save to server"),
            (false, Outcome::Ahead) => {
                ("The server save will move back.", "Replace server position")
            }
            (false, _) => (
                "The server save will move forward.",
                "Replace server position",
            ),
        };
        let mut page = Screen::new(frame, title)?;
        page.passage(191, source)?;
        page.rule(300);
        page.center(358, 26, effect)?;
        let detail = if restore {
            "The server position will stay the same."
        } else {
            "Your position here will stay the same."
        };
        page.center(418, 23, detail)?;
        page.button(Target::Confirm, button, self.focus == 1)?;
        if self.result != Outcome::Missing {
            page.center(
                630,
                24,
                if restore {
                    "This replaces the save on this reader."
                } else {
                    "This replaces the save on the server."
                },
            )?;
        }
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
            (Stage::Compare, Target::Reader | Target::Server) => {
                self.stage = Stage::Confirm(if target == Target::Reader {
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
