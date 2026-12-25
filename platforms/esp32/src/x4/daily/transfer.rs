//! A comparison offers directions, never an immediate write. The host owns
//! the exact review and must recheck both saves before acting on Confirm.
use super::{Button, Event, Frame, Gesture, Outcome, Result, Transfer, UI_FONT, draw_list, touch};
use core::cell::Cell;
use sinopia_core::{Input, PixelFormat};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum Action {
    None,
    Redraw,
    Keep,
    Confirm(Transfer),
}

pub(super) struct Menu {
    result: Outcome,
    upload: Transfer,
    pending: Option<Transfer>,
    focus: usize,
    hits: Cell<Option<Hits>>,
}

impl Menu {
    pub(super) fn new(result: Outcome, upload: Transfer) -> Self {
        Self {
            result,
            upload,
            pending: None,
            focus: 1,
            hits: Cell::new(None),
        }
    }

    // The comparison starts at Resume. On confirmation only the final
    // two rows are actionable, with Cancel first. The last row sits below
    // all initial choices so a repeated tap cannot authorize a change.
    fn actions(&self) -> (usize, usize) {
        if self.pending.is_some() {
            return (4, 5);
        }
        match (self.result, self.upload) {
            (Outcome::Ahead | Outcome::Behind, Transfer::Publish | Transfer::SetNow) => (1, 3),
            (Outcome::Missing, Transfer::Publish | Transfer::SetNow) => (1, 2),
            _ => (1, 1), // Defensive fallback for an ineligible review.
        }
    }

    fn status(&self) -> &'static str {
        match self.result {
            Outcome::Ahead => "Server is ahead",
            Outcome::Behind => "Reader is ahead",
            Outcome::Missing => "No server save",
            _ => "Check again",
        }
    }

    fn confirmation(&self, action: Transfer) -> (&'static str, [&'static str; 6]) {
        let status = self.status();
        let send = "Send reader position?";
        match action {
            Transfer::Restore => {
                let direction = if self.result == Outcome::Behind {
                    "back to the server save."
                } else {
                    "up to the server save."
                };
                (
                    "Use server position?",
                    [
                        status,
                        "This reader will move",
                        direction,
                        "Server unchanged.",
                        "Cancel",
                        "Replace reader save",
                    ],
                )
            }
            Transfer::Publish => {
                let (effect, confirm) = match self.result {
                    Outcome::Missing => ("Set server progress", "Create server save"),
                    Outcome::Ahead => ("Move the server back", "Replace server save"),
                    _ => ("Move the server ahead", "Replace server save"),
                };
                (
                    send,
                    [
                        status,
                        effect,
                        "to this passage.",
                        "No remote undo.",
                        "Cancel",
                        confirm,
                    ],
                )
            }
            Transfer::SetNow => {
                let effect = match self.result {
                    Outcome::Missing => "Create a server save.",
                    Outcome::Ahead => "Move the server back.",
                    _ => "Move the server ahead.",
                };
                (
                    send,
                    [
                        status,
                        effect,
                        "Reading time unknown.",
                        "Use current time?",
                        "Cancel",
                        "Set BookOrbit now",
                    ],
                )
            }
        }
    }

    pub(super) fn draw(&self, frame: &mut Frame) -> Result<()> {
        self.hits.set(None);
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err("Expected X4 Pro frame".into());
        }
        frame.clear();
        let (_, last) = self.actions();
        if let Some(action) = self.pending {
            let (title, rows) = self.confirmation(action);
            draw_list(frame, UI_FONT, title, &rows, self.focus)?;
        } else {
            let upload = if self.upload == Transfer::SetNow {
                "Send to BookOrbit"
            } else {
                "Send reader position"
            };
            let mut rows = [
                self.status(),
                "Resume reading",
                "Use server position",
                upload,
            ];
            if self.result == Outcome::Missing {
                rows[2] = upload;
            }
            draw_list(frame, UI_FONT, "KOReader Sync", &rows[..=last], self.focus)?;
        }
        self.hits.set(Hits::measure(frame, last + 1));
        Ok(())
    }

    pub(super) fn input(&mut self, event: Event) -> Action {
        let (first, last) = self.actions();
        let row = match event {
            Event::Button(Button::HoldMiddle) => return Action::Keep,
            Event::Button(Button::Page(key)) => {
                let old = self.focus;
                self.focus = match key {
                    Input::Previous => old.saturating_sub(1).max(first),
                    Input::Next => (old + 1).min(last),
                };
                return if self.focus == old {
                    Action::None
                } else {
                    Action::Redraw
                };
            }
            Event::Button(Button::Middle) => self.focus,
            Event::Touch(Gesture::Tap(x, y)) => {
                let Some(row) = self.hits.get().and_then(|hits| hits.row(x, y)) else {
                    return Action::None;
                };
                row
            }
            _ => return Action::None,
        };
        if row < first || row > last {
            return Action::None;
        }
        if row == first {
            return Action::Keep;
        }
        if let Some(action) = self.pending {
            // No confirmation from stale input or after a failed redraw.
            if self.hits.take().is_none() {
                return Action::None;
            }
            return Action::Confirm(action);
        }
        self.pending = Some(if row == last {
            self.upload
        } else {
            Transfer::Restore
        });
        self.focus = self.actions().0;
        self.hits.set(None);
        Action::Redraw
    }
}

// Input has no frame. Cache the shared list's horizontal extent and row
// pitch at draw time without retaining a frame or allocating a second one.
#[derive(Clone, Copy)]
struct Hits {
    left: u16,
    right: u16,
    top: u16,
    pitch: u16,
}

impl Hits {
    fn measure(frame: &Frame, count: usize) -> Option<Self> {
        let mut row = (0..800).filter(|&y| touch::list_row(frame, count, 240, y) == Some(0));
        let top = row.next()?;
        let pitch = row.next_back()? + 1 - top;
        let mut columns = (0..480).filter(|&x| touch::list_row(frame, count, x, top) == Some(0));
        Some(Self {
            left: columns.next()?,
            right: columns.next_back()? + 1,
            top,
            pitch,
        })
    }

    fn row(self, x: u16, y: u16) -> Option<usize> {
        if !(self.left..self.right).contains(&x) {
            return None;
        }
        Some(usize::from(y.checked_sub(self.top)? / self.pitch))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Outcome::{Ahead, Behind, Missing};
    use Transfer::{Publish, Restore, SetNow};

    const SELECT: Event = Event::Button(Button::Middle);
    const BACK: Event = Event::Button(Button::HoldMiddle);
    const PREV: Event = Event::Button(Button::Page(Input::Previous));
    const NEXT: Event = Event::Button(Button::Page(Input::Next));

    fn frame() -> Frame {
        Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap()
    }

    fn tap(y: u16) -> Event {
        Event::Touch(Gesture::Tap(240, y))
    }

    #[test]
    fn resume_and_cancel_are_the_defaults() {
        let mut frame = frame();
        for (result, y) in [(Ahead, 400), (Behind, 400), (Missing, 424)] {
            for exit in [SELECT, BACK, tap(y)] {
                let mut menu = Menu::new(result, Publish);
                menu.draw(&mut frame).unwrap();
                assert_eq!(menu.input(PREV), Action::None);
                assert_eq!(menu.input(exit), Action::Keep);
            }
            for exit in [SELECT, BACK, tap(496)] {
                let mut menu = Menu::new(result, SetNow);
                menu.draw(&mut frame).unwrap();
                assert_eq!(menu.input(tap(y + 48)), Action::Redraw);
                menu.draw(&mut frame).unwrap();
                assert_eq!(menu.input(PREV), Action::None);
                assert_eq!(menu.input(exit), Action::Keep);
            }
        }
    }

    #[test]
    fn touch_and_keys_agree_on_both_directions_and_first_upload() {
        let mut frame = frame();
        for upload in [Publish, SetNow] {
            for (result, y, expected) in [
                (Ahead, 448, Restore),
                (Behind, 448, Restore),
                (Ahead, 496, upload),
                (Behind, 496, upload),
                (Missing, 472, upload),
            ] {
                for keys in [false, true] {
                    let mut menu = Menu::new(result, upload);
                    menu.draw(&mut frame).unwrap();
                    if keys {
                        for _ in 0..if y == 496 { 2 } else { 1 } {
                            assert_eq!(menu.input(NEXT), Action::Redraw);
                        }
                        if expected != Restore {
                            assert_eq!(menu.input(NEXT), Action::None);
                        }
                        menu.draw(&mut frame).unwrap();
                    }
                    assert_eq!(
                        menu.input(if keys { SELECT } else { tap(y) }),
                        Action::Redraw
                    );
                    assert_eq!(menu.input(tap(544)), Action::None);
                    menu.draw(&mut frame).unwrap();
                    if keys {
                        assert_eq!(menu.input(NEXT), Action::Redraw);
                        assert_eq!(menu.input(NEXT), Action::None);
                        menu.draw(&mut frame).unwrap();
                    }
                    let confirm = if keys { SELECT } else { tap(544) };
                    assert_eq!(menu.input(confirm), Action::Confirm(expected));
                    assert_eq!(menu.input(confirm), Action::None);
                }
            }
        }
    }

    #[test]
    fn shared_list_boundaries_and_repeated_taps_are_safe() {
        let mut frame = frame();
        for (result, count) in [(Ahead, 4), (Missing, 3)] {
            let mut menu = Menu::new(result, Publish);
            menu.draw(&mut frame).unwrap();
            for rows in [count, 6] {
                let hits = menu.hits.get().unwrap();
                for x in [0, 71, 72, 240, 407, 408, 479, 480, u16::MAX] {
                    for y in 0..=800 {
                        let hit = hits.row(x, y).filter(|&row| row < rows);
                        assert_eq!(hit, touch::list_row(&frame, rows, x, y));
                    }
                }
                assert_eq!(
                    menu.input(Event::Touch(Gesture::Hold(240, 544))),
                    Action::None
                );
                assert_eq!(menu.input(Event::Poll), Action::None);
                if rows == count {
                    let y = if count == 4 { 496 } else { 472 };
                    assert_eq!(menu.input(tap(y)), Action::Redraw);
                    menu.draw(&mut frame).unwrap();
                }
            }
            for y in 0..800 {
                if touch::list_row(&frame, count, 240, y).is_some_and(|row| row >= 2) {
                    assert!(!matches!(menu.input(tap(y)), Action::Confirm(_)));
                }
            }
            assert_eq!(menu.input(NEXT), Action::Redraw);
            assert_eq!(menu.input(BACK), Action::Keep);
        }
    }

    #[test]
    fn confirmation_warnings_fit_and_set_now_requires_explicit_time_consent() {
        use sinopia_core::{TextReader, TextStyle};
        // draw_list gives a row 12 units of 24 px, with a 30 px font.
        let line = Frame::with_format(292, 48, PixelFormat::Mono1, 1776).unwrap();
        let style = TextStyle {
            font_size: 30,
            margin: 2,
            line_gap: 48,
        };
        for result in [Ahead, Behind, Missing] {
            let menu = Menu::new(result, Publish);
            for action in [Restore, Publish, SetNow] {
                if result == Missing && action == Restore {
                    continue;
                }
                let (title, rows) = menu.confirmation(action);
                for label in core::iter::once(title).chain(rows) {
                    assert!(
                        TextReader::new(label, UI_FONT, &line, style)
                            .unwrap()
                            .is_last(),
                        "{label}"
                    );
                }
                assert_eq!(rows[4], "Cancel");
                assert_eq!(rows.contains(&"Use current time?"), action == SetNow);
                if action == SetNow {
                    assert_eq!(rows[5], "Set BookOrbit now");
                    assert!(rows.contains(&"Reading time unknown."));
                }
            }
        }
    }

    #[test]
    fn failed_draw_or_ineligible_review_cannot_authorize_a_transfer() {
        let mut frame = frame();
        for (result, upload) in [
            (Outcome::Unmapped, Publish),
            (Outcome::Same, SetNow),
            (Ahead, Restore),
        ] {
            let mut menu = Menu::new(result, upload);
            menu.draw(&mut frame).unwrap();
            assert_eq!(menu.input(tap(496)), Action::None);
            assert_eq!(menu.input(NEXT), Action::None);
            assert_eq!(menu.input(SELECT), Action::Keep);
        }
        let mut menu = Menu::new(Ahead, Publish);
        menu.draw(&mut frame).unwrap();
        assert_eq!(menu.input(tap(496)), Action::Redraw);
        menu.draw(&mut frame).unwrap();
        assert_eq!(menu.input(NEXT), Action::Redraw);
        let mut wrong = Frame::with_format(800, 480, PixelFormat::Mono1, 48000).unwrap();
        assert!(menu.draw(&mut wrong).is_err());
        assert_eq!(menu.input(tap(544)), Action::None);
        assert_eq!(menu.input(SELECT), Action::None);
        assert_eq!(menu.input(BACK), Action::Keep);
    }
}
