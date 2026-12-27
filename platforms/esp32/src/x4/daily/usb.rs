//! Only an explicit upload or export screen owns a serial session. Keep the draft
//! and the suspended reading frame, and release the buffer before refresh.
mod receive;
use super::{
    Button, Display, Event, Frame, Gesture, Host, Reader, Result, UsbSerial, View, appearance, io,
    review::screen::{Screen, Target},
};
use alloc::boxed::Box;
use receive::{End, Receiver};
use sinopia_device::typography::InstallError;

pub(super) struct Panel {
    draft: Option<appearance::Editor>,
    transfer: core::result::Result<Receiver, End>,
    apply: bool,
    preview: Option<usize>,
    from_fonts: bool,
    exporting: bool,
    milestone: usize,
}

impl Panel {
    pub(super) fn active(&self) -> bool {
        self.transfer.is_ok()
    }

    fn installed(&self) -> bool {
        matches!(
            self.transfer,
            Err(End::Image | End::Installed | End::LostReceipt)
        )
    }

    pub(super) fn draw(&self, frame: &mut Frame, root: &std::path::Path) -> Result<()> {
        let mut screen = Screen::new(
            frame,
            if self.exporting {
                "Export diagnostics"
            } else if self.from_fonts {
                "Installed fonts"
            } else {
                "USB transfer"
            },
        )?;
        if let Some(i) = self.preview {
            let catalog = appearance::catalog(root);
            let Some(bytes) = catalog.font_bytes(i) else {
                return Err("Font unavailable".into());
            };
            let face = sinopia_core::controls::bookshelf::Labels::new(bytes)?;
            screen.center(
                138,
                26,
                if self.from_fonts {
                    "Font preview"
                } else {
                    "Font installed"
                },
            )?;
            face.line(screen.frame, 115., "Aa", 24..456, 244, true);
            face.line(screen.frame, 34., catalog.font_name(i), 24..456, 340, true);
            screen.rule(389);
            for (i, line) in [
                "By the time Elin reached the",
                "harbor, the mist had lifted.",
            ]
            .iter()
            .enumerate()
            {
                face.line(screen.frame, 27., line, 24..456, 437 + 38 * i, false);
            }
            screen.button(Target::Confirm, "Use as default", self.apply)?;
            return screen.button(Target::Cancel, "Done", !self.apply);
        }
        if let Ok(rx) = &self.transfer
            && let Some((name, done, total)) = rx.progress()
        {
            let image = name == receive::IMAGE;
            screen.center(
                212,
                34,
                if self.exporting {
                    "Sending to computer"
                } else if image {
                    "Receiving image"
                } else {
                    "Receiving font"
                },
            )?;
            if !self.exporting {
                sinopia_core::controls::bookshelf::Labels::new(sinopia_fonts::SANS)?.line(
                    screen.frame,
                    25.,
                    if image { "Sleep screen" } else { name },
                    24..456,
                    285,
                    true,
                );
            }
            screen.bar(24, 390, 432, 2);
            screen.bar(24, 385, 432 * done / total, 12);
            screen.center(
                449,
                26,
                &alloc::format!(
                    "{}%   ·   {} / {} KB",
                    done * 100 / total,
                    done.div_ceil(1024),
                    total.div_ceil(1024)
                ),
            )?;
            return screen.button(Target::Cancel, "Stop transfer", true);
        }
        let label = match &self.transfer {
            Ok(_) if self.exporting => "Waiting for computer",
            Err(End::Exported) => "Diagnostics sent",
            Ok(rx) if rx.allow_image => "Waiting for file",
            Ok(_) => "Waiting for font",
            Err(End::Image) => "Sleep image installed",
            Err(End::Installed | End::LostReceipt) => "Font installed",
            Err(End::Cancelled) => "Transfer cancelled",
            Err(End::Disconnected) => "USB unavailable",
            Err(End::Timeout) => "Transfer timed out",
            Err(End::BadData) => "Transfer incomplete",
            Err(End::Rejected(error)) => match error {
                InstallError::Name => "Invalid filename",
                InstallError::Size => "Invalid file size",
                InstallError::Invalid => "Invalid TrueType font",
                InstallError::Full => "Font library full",
                InstallError::Exists => "Font already exists",
                InstallError::Storage => "Check SD card",
                InstallError::Memory => "Insufficient memory",
            },
        };
        screen.center(300, 30, label)?;
        if matches!(self.transfer, Err(End::Image)) {
            screen.button(Target::Confirm, "Use for sleep", self.apply)?;
            return screen.button(Target::Cancel, "Done", !self.apply);
        }
        if self.installed() {
            screen.button(Target::Confirm, "Sleep to load font", self.apply)?;
        }
        screen.button(
            Target::Cancel,
            if self.active() { "Cancel" } else { "Back" },
            !self.apply,
        )
    }

    fn cancel(&mut self, host: &mut impl Host) {
        if let Ok(transfer) = &self.transfer {
            if let Some(port) = host.usb() {
                transfer.cancel(port);
                port.close();
            }
            self.transfer = Err(End::Cancelled);
        }
    }
}

impl Reader<'_> {
    pub(super) fn open_usb(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
    ) -> Result<bool> {
        let overlay = self.overlay.as_mut().ok_or("Missing editor")?;
        let View::Appearance(draft, false) =
            core::mem::replace(&mut overlay.view, View::Warning("No editor"))
        else {
            return Err("Expected global settings".into());
        };
        self.start_usb(panel, host, Some(draft))
    }

    pub(super) fn preview_font(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        index: usize,
    ) -> Result<bool> {
        let overlay = self.overlay.as_mut().ok_or("Missing font browser")?;
        overlay.view = View::Usb(Box::new(Panel {
            draft: None,
            transfer: Err(End::Installed),
            apply: false,
            preview: Some(index),
            from_fonts: true,
            exporting: false,
            milestone: 0,
        }));
        self.redraw(panel)
    }

    fn apply_font(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        index: usize,
    ) -> Result<bool> {
        let root = self.root;
        let mut prefs = appearance::defaults(root);
        let fonts = appearance::catalog(root);
        prefs.settings.font = index;
        let plain = self.plain_page();
        let session = &mut self.app.session;
        let overlay = self.overlay.as_mut().ok_or("Missing font preview")?;
        let save = || -> Result<()> {
            appearance::store(root, None, fonts, prefs)?;
            Ok(())
        };
        let affected = session.displayed().is_some()
            && !appearance::overrides(root, session.reader().book_id());
        let result = if affected {
            session.restyle(&mut overlay.frame, prefs, |_| save())
        } else {
            save()
        };
        if result.is_err() {
            return self.show(panel, host, View::Warning("Cannot set default font"));
        }
        if affected && plain {
            core::mem::swap(&mut self.app.frame, &mut overlay.frame);
        }
        self.preferences(panel, host, Some("Reading default updated"))
    }

    pub(super) fn install_font(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
    ) -> Result<bool> {
        self.start_usb(panel, host, None)
    }

    pub(super) fn export_diagnostics(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
    ) -> Result<bool> {
        let session = self
            .diagnostics
            .export(self.root)
            .map_err(|_| End::Rejected(InstallError::Storage))
            .and_then(Receiver::export);
        self.start_transfer(panel, host, None, session, true)
    }

    fn start_usb(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        draft: Option<appearance::Editor>,
    ) -> Result<bool> {
        self.start_transfer(panel, host, draft, Receiver::new(), false)
    }

    fn start_transfer(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        draft: Option<appearance::Editor>,
        session: core::result::Result<Receiver, End>,
        exporting: bool,
    ) -> Result<bool> {
        let overlay = self.overlay.as_mut().ok_or("Missing USB destination")?;
        let transfer = session.and_then(|mut receiver| {
            receiver.allow_image = !exporting && draft.is_none();
            let port = host.usb().ok_or(End::Disconnected)?;
            if port.open().is_err() {
                port.close();
                return Err(End::Disconnected);
            }
            Ok(receiver)
        });
        overlay.view = View::Usb(Box::new(Panel {
            draft,
            transfer,
            apply: false,
            preview: None,
            from_fonts: false,
            exporting,
            milestone: 0,
        }));
        self.redraw(panel)
    }

    pub(super) fn abort_usb(&mut self, host: &mut impl Host) {
        if let Some(View::Usb(usb)) = self.overlay.as_mut().map(|o| &mut o.view) {
            usb.cancel(host);
        }
    }

    pub(super) fn usb_input(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        event: Event,
    ) -> Result<bool> {
        let overlay = self.overlay.as_mut().ok_or("Missing USB screen")?;
        let View::Usb(usb) = &mut overlay.view else {
            return Ok(false);
        };
        let done = usb.installed();
        let confirm = matches!(event, Event::Button(Button::Middle)) && usb.apply
            || matches!(event,Event::Touch(Gesture::Tap(x,y)) if Target::Confirm.contains(x,y));
        if done && confirm {
            if matches!(usb.transfer, Err(End::Image)) {
                let mut options = self.options;
                options.sleep = super::sleep::Mode::Custom;
                if options.save(self.root).is_err() {
                    return self.show(panel, host, View::Warning("Cannot save sleep screen"));
                }
                self.options = options;
                return self.device_menu(panel, host);
            }
            if let Some(index) = usb.preview {
                return self.apply_font(panel, host, index);
            }
            return self.sleep(panel, host);
        }
        match event {
            Event::Poll => {
                let Ok(rx) = &mut usb.transfer else {
                    return Ok(false);
                };
                let result = if let Some(port) = host.usb() {
                    let Some(end) = rx.poll(self.root, port) else {
                        // Full e-ink updates block the serial loop. Only show
                        // the filename and the halfway mark, never each ACK.
                        if let Some((_, done, total)) = rx.progress() {
                            // Small snapshots complete faster than a single e-ink refresh.
                            if usb.exporting && total <= 1024 {
                                return Ok(false);
                            }
                            let milestone = 1 + usize::from(done >= total / 2);
                            if usb.milestone != milestone {
                                usb.milestone = milestone;
                                return self.redraw(panel);
                            }
                        }
                        return Ok(false);
                    };
                    usb.preview = rx.index;
                    port.close();
                    end
                } else {
                    End::Disconnected
                };
                usb.transfer = Err(result);
                return self.redraw(panel);
            }
            Event::Button(Button::Page(_)) if done => {
                usb.apply = !usb.apply;
                return self.redraw(panel);
            }
            Event::Touch(Gesture::Tap(x, y)) if Target::Cancel.contains(x, y) => (),
            Event::Button(Button::Middle | Button::HoldMiddle) => (),
            _ => return Ok(false),
        }
        usb.cancel(host);
        let View::Usb(usb) = core::mem::replace(&mut overlay.view, View::Warning("USB closed"))
        else {
            unreachable!()
        };
        if usb.exporting {
            return self.diagnostics_menu(panel, host, None);
        }
        if usb.from_fonts {
            return self.hardware_menu(panel, host, super::device::Item::Fonts);
        }
        let Some(draft) = usb.draft else {
            return self.device_menu(panel, host);
        };
        overlay.view = View::Appearance(draft, false);
        self.redraw(panel)
    }
}
