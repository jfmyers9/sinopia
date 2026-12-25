//! Small menus share one ordered set of controls for buttons, touch and drawing.
use super::{Action, Button, CHECK, Event, Form, Gesture, Input, ORIGIN, Rect, Route};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Choice {
    Check,
    Edit,
    Cancel,
    Via(Route),
    SignOut,
    Back,
}

impl Choice {
    pub(super) fn saved(self) -> bool {
        matches!(self, Self::Check | Self::Edit | Self::Cancel)
    }

    pub(super) fn controls(self, persistent: bool) -> &'static [Self] {
        use Choice::*;
        if self.saved() {
            &[Check, Edit, Cancel]
        } else if persistent {
            &[Via(Route::Direct), Via(Route::Tailscale), SignOut, Back]
        } else {
            &[Via(Route::Direct), Via(Route::Tailscale), Back]
        }
    }

    pub(super) fn button(self) -> (Rect, &'static str) {
        match self {
            Self::Check => (Rect(204, 672, 256, 64), "Check progress"),
            Self::Edit => (Rect(20, 554, 440, 72), "Edit setup"),
            Self::Cancel => (Rect(20, 672, 168, 64), "Cancel"),
            Self::Via(route) => (
                Rect(30, if route == Route::Direct { 220 } else { 320 }, 420, 80),
                route.label(),
            ),
            Self::SignOut => (Rect(30, 440, 420, 80), "Sign out of Tailscale"),
            Self::Back => (Rect(30, 672, 420, 64), "Back"),
        }
    }
}

impl Form {
    pub(super) fn menu_input(&mut self, focus: Choice, event: Event) -> Action {
        let controls = focus.controls(self.persistent_tailnet);
        let picked = match event {
            Event::Button(Button::HoldMiddle) if focus.saved() => Choice::Cancel,
            Event::Button(Button::HoldMiddle) => Choice::Back,
            Event::Button(Button::Middle) => focus,
            Event::Button(Button::Page(key)) => {
                let i = controls
                    .iter()
                    .position(|&c| c == focus)
                    .expect("active menu");
                let count = controls.len();
                self.menu = Some(
                    controls[match key {
                        Input::Next => (i + 1) % count,
                        Input::Previous => (i + count - 1) % count,
                    }],
                );
                return Action::Redraw;
            }
            Event::Touch(Gesture::Tap(x, y)) => {
                let Some(&hit) = controls.iter().find(|c| c.button().0.hit(x, y)) else {
                    return Action::None;
                };
                hit
            }
            _ => return Action::None,
        };

        self.menu = None;
        match picked {
            // Return to full setup if saving or the check fails and needs correction.
            Choice::Check => return self.activate(CHECK),
            Choice::Cancel => return self.close(),
            Choice::Edit => self.focus = 0,
            Choice::Via(route) if self.route != route => {
                // The two routes have disjoint address spaces. Never carry a
                // password across a change of server, even before an edit.
                self.route = route;
                self.values[ORIGIN].truncate(0);
                self.clear_sync_password();
                self.focus = ORIGIN;
            }
            Choice::SignOut => self.signing_out = Some(false),
            Choice::Via(_) | Choice::Back => {}
        }
        Action::Redraw
    }
}
