//! Only the explicit install screen owns a serial session. Keep the draft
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
    sleep_selected: bool,
}

impl Panel {
    pub(super) fn active(&self) -> bool {
        self.transfer.is_ok()
    }

    fn installed(&self) -> bool {
        matches!(self.transfer, Err(End::Installed | End::LostReceipt))
    }

    pub(super) fn draw(&self, frame: &mut Frame) -> Result<()> {
        let mut screen = Screen::new(frame, "Install via USB")?;
        let label = match &self.transfer {
            Ok(_) => "Waiting for font",
            Err(End::Installed | End::LostReceipt) => "Font installed",
            Err(End::Cancelled) => "Transfer cancelled",
            Err(End::Disconnected) => "USB unavailable",
            Err(End::Timeout) => "Transfer timed out",
            Err(End::BadData) => "Transfer incomplete",
            Err(End::Rejected(error)) => match error {
                InstallError::Name => "Invalid filename",
                InstallError::Size => "Invalid font size",
                InstallError::Invalid => "Invalid TrueType font",
                InstallError::Full => "Font library full",
                InstallError::Exists => "Font already exists",
                InstallError::Storage => "Check SD card",
                InstallError::Memory => "Insufficient memory",
            },
        };
        screen.center(300, 30, label)?;
        if self.installed() {
            screen.button(Target::Confirm, "Sleep to load font", self.sleep_selected)?;
        }
        screen.button(
            Target::Cancel,
            if self.active() { "Cancel" } else { "Back" },
            !self.sleep_selected,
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

    pub(super) fn install_font(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
    ) -> Result<bool> {
        self.start_usb(panel, host, None)
    }

    fn start_usb(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        draft: Option<appearance::Editor>,
    ) -> Result<bool> {
        let overlay = self.overlay.as_mut().ok_or("Missing USB destination")?;
        let transfer = Receiver::new().and_then(|receiver| {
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
            sleep_selected: false,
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
        match event {
            Event::Poll => {
                let Ok(rx) = &mut usb.transfer else {
                    return Ok(false);
                };
                let result = if let Some(port) = host.usb() {
                    let Some(end) = rx.poll(self.root, port) else {
                        return Ok(false);
                    };
                    port.close();
                    end
                } else {
                    End::Disconnected
                };
                usb.transfer = Err(result);
                return self.redraw(panel);
            }
            Event::Button(Button::Page(_)) if done => {
                usb.sleep_selected = !usb.sleep_selected;
                return self.redraw(panel);
            }
            Event::Button(Button::Middle) if done && usb.sleep_selected => {
                return self.sleep(panel, host);
            }
            Event::Touch(Gesture::Tap(x, y)) if done && Target::Confirm.contains(x, y) => {
                return self.sleep(panel, host);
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
        let Some(draft) = usb.draft else {
            return self.device_menu(panel, host);
        };
        overlay.view = View::Appearance(draft, false);
        self.redraw(panel)
    }
}
