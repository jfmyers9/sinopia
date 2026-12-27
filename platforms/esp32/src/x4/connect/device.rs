//! Device settings use the same keyboard and picker as the session form.
//! No Wi-Fi password belongs to the account editor.
use super::*;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::x4) enum Mode {
    #[default]
    Session,
    Network,
    Account,
    Enroll,
    Run,
}

pub(super) const DELETE: usize = 11;
pub(super) const EDIT: usize = 12;
pub(super) const TEST: usize = 13;
pub(super) const ACCESS: usize = 14;

impl Form {
    pub(in crate::x4) fn configure(&mut self, mode: Mode, enabled: bool) {
        self.mode = mode;
        self.menu = None;
        self.summary = mode == Mode::Account && self.saved;
        if mode == Mode::Network {
            self.focus = 0;
        } else {
            self.focus = ORIGIN;
            // A suggested catalog address is not a saved service choice.
            if !self.saved && self.uses_tailnet() != enabled {
                self.values[ORIGIN].truncate(0);
            }
            // Never route a device service by its name. A saved address
            // incompatible with the global setting must be corrected.
            self.route = if enabled && self.supports_tailnet {
                Route::Tailscale
            } else {
                Route::Direct
            };
            self.remember = self.save_passwords || mode == Mode::Account;
            if self.summary {
                self.focus = EDIT;
            }
            if !self.saved && mode == Mode::Account {
                self.save_passwords = true;
            }
        }
    }

    /// A network selected from an explicit scan already has a name.
    /// Start with a fresh password, never a saved key from another SSID.
    pub(in crate::x4) fn join_network(&mut self, name: &str) -> io::Result<()> {
        self.set_network(name, "")?;
        self.open_editor(1);
        Ok(())
    }

    pub(in crate::x4) fn saved_network(&mut self, name: &str, password: &str) -> io::Result<()> {
        self.set_network(name, password)?;
        self.saved = true;
        self.focus = WIFI;
        Ok(())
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
        self.saved && (self.public_catalog() || self.recalled[4]) && self.valid_account().is_ok()
    }

    pub(in crate::x4) fn valid_account(&self) -> Result<(), &'static str> {
        for i in ORIGIN..if self.public_catalog() { 3 } else { 5 } {
            if i == 3 && self.catalog && self.values[3].text().contains(':') {
                return Err("Use an OPDS username without colons.");
            }
            if let Some(message) = invalid(i, self.values[i].text(), self.supports_tailnet) {
                return Err(if i == 4 && self.catalog {
                    "Enter the OPDS password."
                } else {
                    message
                });
            }
        }
        if let Some(error) = self.route_error() {
            return Err(error);
        }
        Ok(())
    }

    pub(in crate::x4) fn route_error(&self) -> Option<&'static str> {
        (Route::for_origin(self.values[ORIGIN].text())? != self.route).then_some(match self.route {
            Route::Direct => "Enable Tailscale in Settings",
            Route::Tailscale => "Turn off Tailscale in Settings",
        })
    }

    pub(super) fn controls(&self) -> impl Iterator<Item = usize> + '_ {
        let wifi = self.mode == Mode::Network;
        [
            EDIT,
            0,
            1,
            ORIGIN,
            3,
            4,
            SERVER_TYPE,
            ACCESS,
            REMEMBER,
            TEST,
            DELETE,
            CANCEL,
            WIFI,
            CHECK,
        ]
        .into_iter()
        .filter(move |&i| {
            if self.summary {
                return matches!(i, EDIT | TEST | DELETE | CANCEL);
            }
            match i {
                0 => wifi && !self.saved,
                1 | WIFI => wifi,
                ORIGIN => !wifi,
                3 | 4 => !wifi && !self.public_catalog(),
                SERVER_TYPE => !wifi && !self.catalog,
                ACCESS => !wifi && self.catalog,
                REMEMBER => {
                    !wifi && !self.public_catalog() && (self.mode == Mode::Account || !self.saved)
                }
                DELETE => wifi && self.saved,
                TEST => self.mode == Mode::Account,
                EDIT => false,
                _ => true,
            }
        })
    }

    pub(super) fn area(&self, i: usize) -> Rect {
        match i {
            0..=4 => target(if self.mode == Mode::Network {
                i
            } else {
                i - ORIGIN
            }),
            SERVER_TYPE | ACCESS => Rect(20, 382, 440, 68),
            REMEMBER => Rect(20, 464, 440, 68),
            TEST if self.summary => Rect(20, 536, 440, 68),
            DELETE if self.mode == Mode::Network => Rect(20, 546, 440, 68),
            DELETE | WIFI | TEST => Rect(20, 672, 210, 64),
            CHECK if self.mode == Mode::Run => Rect(20, 672, 440, 64),
            CHECK | EDIT => Rect(250, 672, 210, 64),
            CANCEL => Rect(24, 14, 108, 60),
            _ => unreachable!(),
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
            EDIT => {
                self.summary = false;
                self.focus = ORIGIN;
                Action::Redraw
            }
            ACCESS => {
                self.public_catalog = match event {
                    Event::Touch(Gesture::Tap(x, _)) => x < 240,
                    _ => !self.public_catalog,
                };
                if self.public_catalog {
                    self.values[3].truncate(0);
                    self.clear_sync_password();
                }
                Action::Redraw
            }
            DELETE => Action::ForgetAccount,
            CHECK | TEST => {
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
                if index == TEST {
                    Action::TestService
                } else {
                    Action::Check
                }
            }
            _ => self.activate(index),
        }
    }
}
