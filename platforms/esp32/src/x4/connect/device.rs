//! Device settings use the same keyboard and picker as the session form.
//! No Wi-Fi password belongs to the account editor.
use super::*;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::x4) enum Mode {
    #[default]
    Session,
    Network,
    Account,
    Run,
}

pub(super) const DELETE: usize = 11;

impl Form {
    pub(in crate::x4) fn configure(&mut self, mode: Mode, enabled: bool) {
        self.mode = mode;
        self.menu = None;
        self.enabled = enabled;
        if mode == Mode::Network {
            self.focus = 0;
        } else {
            self.focus = ORIGIN;
            // A suggested catalog address is not a saved service choice.
            if !self.saved && self.uses_tailnet() != enabled {
                self.values[ORIGIN].truncate(0);
            }
            if self.values[ORIGIN].0.is_empty() {
                self.route = if enabled {
                    Route::Tailscale
                } else {
                    Route::Direct
                };
            }
            self.remember = self.save_passwords || mode == Mode::Account;
            self.save_passwords = self.remember;
        }
    }

    pub(in crate::x4) fn set_network(&mut self, name: &str, password: &str) -> std::io::Result<()> {
        for (i, s) in [(0, name), (1, password)] {
            self.values[i].truncate(0);
            self.values[i]
                .0
                .try_reserve_exact(s.len())
                .map_err(|_| io::ErrorKind::OutOfMemory)?;
            self.values[i].0.extend_from_slice(s.as_bytes());
        }
        self.recalled[1] = !password.is_empty();
        Ok(())
    }

    pub(in crate::x4) fn ready(&self) -> bool {
        self.saved && self.recalled[4] && self.valid_account().is_ok()
    }

    pub(in crate::x4) fn valid_account(&self) -> Result<(), &'static str> {
        for i in ORIGIN..5 {
            if let Some(message) = invalid(i, self.values[i].text(), self.supports_tailnet) {
                return Err(if i == 4 && self.catalog {
                    "Enter the OPDS password."
                } else {
                    message
                });
            }
        }
        if self.uses_tailnet() && !self.enabled {
            return Err("Enable Tailscale in Settings.");
        }
        if Route::for_origin(self.values[ORIGIN].text()) != Some(self.route) {
            return Err(match self.route {
                Route::Direct => "Private name. Check Tailscale settings.",
                Route::Tailscale => "Use a device name or switch to Direct.",
            });
        }
        Ok(())
    }

    pub(super) fn controls(&self) -> impl Iterator<Item = usize> + '_ {
        let wifi = self.mode == Mode::Network;
        [
            0,
            1,
            ORIGIN,
            3,
            4,
            SERVER_TYPE,
            CONNECTION,
            REMEMBER,
            DELETE,
            CANCEL,
            WIFI,
            CHECK,
        ]
        .into_iter()
        .filter(move |&i| match i {
            0 | 1 | WIFI => wifi,
            ORIGIN | 3 | 4 => !wifi,
            SERVER_TYPE => !wifi && !self.catalog,
            CONNECTION => !wifi && self.supports_tailnet && (self.enabled || self.uses_tailnet()),
            REMEMBER => self.mode == Mode::Run && !self.saved,
            DELETE => self.saved && self.mode != Mode::Run,
            _ => true,
        })
    }

    pub(super) fn area(&self, i: usize) -> Rect {
        match i {
            0..=4 => target(if self.mode == Mode::Network {
                i
            } else {
                i - ORIGIN
            }),
            SERVER_TYPE => Rect(20, 382, 440, 68),
            CONNECTION => Rect(20, 464, 440, 68),
            DELETE | REMEMBER => Rect(20, 546, 440, 68),
            CHECK if self.mode != Mode::Network => Rect(148, 672, 312, 64),
            _ => target(i),
        }
    }

    pub(super) fn device_input(&mut self, event: Event) -> Action {
        let index = match event {
            Event::Button(Button::HoldMiddle) => return self.close(),
            Event::Button(Button::Page(key)) => {
                let at = self.controls().position(|i| i == self.focus).unwrap_or(0);
                let next = if key == Input::Next {
                    at + 1
                } else {
                    at.saturating_sub(1)
                };
                let choice = self.controls().nth(next);
                if let Some(i) = choice {
                    self.focus = i;
                    return Action::Redraw;
                }
                return Action::None;
            }
            Event::Button(Button::Middle) => self.focus,
            Event::Touch(Gesture::Tap(x, y)) => {
                let Some(i) = self.controls().find(|&i| self.area(i).hit(x, y)) else {
                    return Action::None;
                };
                i
            }
            _ => return Action::None,
        };
        self.message = None;
        self.focus = index;
        match index {
            CONNECTION => {
                self.route = if self.uses_tailnet() {
                    Route::Direct
                } else {
                    Route::Tailscale
                };
                Action::Redraw
            }
            DELETE => Action::ForgetAccount,
            CHECK => {
                if self.mode == Mode::Network {
                    for i in 0..2 {
                        if let Some(msg) = invalid(i, self.values[i].text(), false) {
                            self.message = Some(msg);
                            self.focus = i;
                            return Action::Redraw;
                        }
                    }
                } else if let Err(msg) = self.valid_account() {
                    self.message = Some(msg);
                    return Action::Redraw;
                }
                Action::Check
            }
            _ => self.activate(index),
        }
    }
}
