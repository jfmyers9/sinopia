//! A deliberate upload separate from progress, setup and the Home shortcut.
use super::{
    Button, Display, Event, Frame, Gesture, Host, Reader, Result, View, connect, device, io,
    review::screen::{Screen, Target},
};
use crate::x4::{profile, time_log};
use alloc::{boxed::Box, format};

pub(super) struct Menu {
    form: Option<Box<connect::Form>>,
    recording: bool,
    missed: bool,
    queued: bool,
    earlier: Option<(u64, u64)>,
    focus: usize,
    presented: bool,
}

impl Menu {
    pub(super) fn present(
        &mut self,
        frame: &mut Frame,
        panel: &mut impl Display<Error = io::Error>,
    ) -> Result<()> {
        self.presented = false;
        let mut page = Screen::new(frame, "BookOrbit reading time")?;
        page.center(126, 26, "This book only")?;
        page.center(184, 23, "Save page times on the SD card.")?;
        page.center(219, 23, "Send them when you choose.")?;
        page.button(
            Target::First,
            if self.recording {
                "Stop recording"
            } else {
                "Start recording"
            },
            self.focus == 1,
        )?;
        page.center(
            278,
            22,
            if self.missed {
                "Some time was not recorded."
            } else if time_log::utc().is_none() {
                "Check progress to set the clock."
            } else if self.queued {
                "Reading time is queued."
            } else {
                "No reading time queued."
            },
        )?;
        if let Some(form) = &self.form {
            let origin = form.fields().2.trim_start_matches("https://");
            page.passage(452, origin)?;
            if self.queued {
                page.button(Target::Confirm, "Send reading time", self.focus == 2)?;
            }
        } else {
            page.center(488, 23, "Save a BookOrbit sync login")?;
            page.center(522, 23, "in Settings to send time.")?;
        }
        if let Some((sessions, ms)) = self.earlier.filter(|(_, ms)| *ms > 0) {
            page.center(612, 21, "Before recording · local only")?;
            page.center(
                647,
                21,
                &format!(
                    "{} · {} sessions",
                    sinopia_device::activity::duration(ms),
                    sessions
                ),
            )?;
        } else {
            page.center(628, 22, "Progress is synced separately.")?;
        }
        page.button(Target::Cancel, "Back", self.focus == 0)?;
        panel.present(frame)?;
        self.presented = true;
        Ok(())
    }
}

impl Reader<'_> {
    pub(super) fn time_menu(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
    ) -> Result<bool> {
        let worker = host.reviewer().ok_or("missing reviewer")?;
        let device = worker.profile_device().ok_or("missing device")?;
        let mut form = Box::new(if worker.tailnet() {
            connect::Form::tailnet()
        } else {
            connect::Form::default()
        });
        profile::restore(self.root, &mut form, Some(device));
        form.configure(
            connect::Mode::Run,
            worker.tailnet() && device::enabled(self.root, device).unwrap_or(false),
        );
        form.set_network("", "")?;
        let session = self.app.session();
        let queued = match time_log::Batch::load(self.root, session.reader().book_id(), 1) {
            Ok(batch) => batch.is_some(),
            Err(_) => return self.show(panel, host, View::Result(super::Outcome::TimeStorage)),
        };
        let Ok(pref) = time_log::preference(self.root, session.reader().book_id()) else {
            return self.show(panel, host, View::Result(super::Outcome::TimeStorage));
        };
        let menu = Menu {
            earlier: pref.earlier,
            form: (form.bookorbit() && form.ready()).then_some(form),
            recording: session.time_log.on,
            missed: session.time_log.failed,
            queued,
            focus: 0,
            presented: false,
        };
        self.show(panel, host, View::ReadingTime(menu))
    }

    pub(super) fn time_input(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        event: Event,
    ) -> Result<bool> {
        let Some(View::ReadingTime(menu)) = self.overlay.as_mut().map(|o| &mut o.view) else {
            return Ok(false);
        };
        if !menu.presented {
            return Ok(false);
        }
        let count = if menu.form.is_some() && menu.queued {
            3
        } else {
            2
        };
        let targets = [Target::Cancel, Target::First, Target::Confirm];
        let target = match event {
            Event::Button(Button::Page(direction)) => {
                let step = if direction == sinopia_core::Input::Next {
                    1
                } else {
                    count - 1
                };
                menu.focus = (menu.focus + step) % count;
                return self.redraw(panel);
            }
            Event::Button(Button::HoldMiddle) => Target::Cancel,
            Event::Button(Button::Middle) => targets[menu.focus],
            Event::Touch(Gesture::Tap(x, y)) => {
                let Some(&target) = targets[..count].iter().find(|t| t.contains(x, y)) else {
                    return Ok(false);
                };
                target
            }
            _ => return Ok(false),
        };
        menu.presented = false;
        match target {
            Target::First => {
                let on = !menu.recording;
                let session = &mut self.app.session;
                let totals = session.tools().totals();
                if time_log::set_enabled(
                    self.root,
                    session.reader().book_id(),
                    on,
                    (totals.sessions, totals.active_ms),
                )
                .is_err()
                {
                    return self.show(panel, host, View::Result(super::Outcome::TimeStorage));
                }
                session.time_log = Default::default();
                session.time_log.on = on;
                self.time_menu(panel, host)
            }
            Target::Confirm => {
                let mut form = menu.form.take().ok_or("missing sync login")?;
                form.send_time = true;
                self.stage(panel, host, View::Setup(form))?;
                self.run_service(panel, host, event)
            }
            _ => self.close(panel, host),
        }
    }
}
