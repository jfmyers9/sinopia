//! USB ownership is scoped to one foreground action. No device access.
#![cfg(all(feature = "sdcard", not(target_os = "espidf")))]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;
use sinopia_core::{Display, Frame, touch::Gesture};
use sinopia_esp32::{
    waveshare::Button,
    x4::{
        Event,
        daily::{Host, Input, Reader, UsbSerial},
    },
};
use std::{fs, io};

#[derive(Default)]
struct HostPort {
    drive: bool,
    active: bool,
    closed: usize,
    queued: Vec<u8>,
    response: Vec<u8>,
    fail: bool,
}

impl UsbSerial for HostPort {
    fn open(&mut self) -> io::Result<()> {
        assert!(!self.active);
        self.active = true;
        Ok(())
    }
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        assert!(self.active);
        if self.fail {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let n = self.queued.len().min(dst.len());
        dst[..n].copy_from_slice(&self.queued[..n]);
        self.queued.drain(..n);
        Ok(n)
    }
    fn send(&mut self, msg: &[u8]) -> io::Result<()> {
        assert!(self.active);
        self.response.extend_from_slice(msg);
        Ok(())
    }
    fn close(&mut self) {
        assert!(self.active);
        self.active = false;
        self.closed += 1;
    }
}

impl Host for HostPort {
    fn supports_usb_drive(&self) -> bool {
        self.drive
    }
    fn usb(&mut self) -> Option<&mut dyn UsbSerial> {
        Some(self)
    }
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}

#[derive(Default)]
struct Panel {
    reject: bool,
    pixels: u32,
}
impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        if self.reject {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.pixels = sinopia_esp32::checksum(frame);
        Ok(())
    }
}

const fn tap(x: u16, y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(x, y)))
}
const POLL: Input = Input::Reader(Event::Poll);
const INSTALL: Input = tap(220, 672);
const MENU: [Input; 2] = [tap(350, 650), tap(240, 126)];
const BACK: Input = Input::Reader(Event::Button(Button::HoldMiddle));
const COMMANDS:&[u8]=b"SNP1 abcdef0123456789 HELLO\nSNP1 abcdef0123456789 BEGIN 32 00000000 New.ttf\nSNP1 abcdef0123456789 DATA 0 0001\n";

#[test]
fn cancel_home_and_power_drop_partial_transfers_and_never_save_the_draft() {
    for exit in [tap(240, 724), BACK, Input::Home, Input::Sleep] {
        let card = card::Card::new();
        let mut host = HostPort::default();
        let mut screen = Panel::default();
        let mut reader = Reader::open(&card.0, &mut host).unwrap();
        reader.start(&mut screen).unwrap();
        for event in [MENU[0], MENU[1], tap(420, 416)] {
            reader.step(&mut screen, event, &mut host).unwrap();
            assert!(!host.active);
        }
        let draft = screen.pixels;
        reader.step(&mut screen, INSTALL, &mut host).unwrap();
        assert!(reader.usb_active() && reader.loading() && host.active);
        host.queued.extend_from_slice(COMMANDS);
        reader.step(&mut screen, POLL, &mut host).unwrap();
        assert!(host.response.ends_with(b" ACK 2\n"));
        assert_eq!(
            reader.step(&mut screen, exit, &mut host).unwrap(),
            exit == Input::Sleep
        );
        assert!(host.response.ends_with(b" ERR CANCELLED\n"));
        assert_eq!(host.closed, 1);
        assert!(!host.active && !reader.loading());
        assert!(!card.0.join("Sinopia/Fonts").exists());
        assert!(!card.0.join("Sinopia/appearance/global.txt").exists());
        if matches!(exit, Input::Reader(_)) {
            assert_eq!(screen.pixels, draft);
        }
    }
}

#[test]
fn keys_enter_install_and_rejected_refresh_or_lost_connection_releases_port() {
    let card = card::Card::new();
    let mut host = HostPort::default();
    let mut screen = Panel::default();
    let mut reader = Reader::open(&card.0, &mut host).unwrap();
    reader.start(&mut screen).unwrap();
    for event in MENU
        .into_iter()
        .chain([Input::Reader(Event::Button(Button::Tools)); 5])
    {
        reader.step(&mut screen, event, &mut host).unwrap();
    }
    assert!(!host.active);
    screen.reject = true;
    assert!(
        reader
            .step(
                &mut screen,
                Input::Reader(Event::Button(Button::Middle)),
                &mut host
            )
            .is_err()
    );
    assert!(!reader.usb_active() && !host.active);
    screen.reject = false;
    reader.step(&mut screen, BACK, &mut host).unwrap();
    reader.step(&mut screen, INSTALL, &mut host).unwrap();
    assert!(reader.usb_active());
    host.fail = true;
    reader.step(&mut screen, POLL, &mut host).unwrap();
    assert!(!reader.loading() && !host.active);
    assert_eq!(host.closed, 2);
    assert!(!card.0.join("Sinopia/Fonts").exists());
}

#[test]
fn per_book_reset_never_arms_usb() {
    let card = card::Card::new();
    fs::write(card.0.join("clock.epub"), card::EPUB).unwrap();
    let mut host = HostPort::default();
    let mut screen = Panel::default();
    let mut reader = Reader::open(&card.0, &mut host).unwrap();
    reader.start(&mut screen).unwrap();
    for event in [
        tap(128, 646),
        tap(120, 180),
        tap(240, 400),
        tap(388, 475),
        INSTALL,
    ] {
        reader.step(&mut screen, event, &mut host).unwrap();
        assert!(!host.active);
    }
    assert!(reader.reading());
    assert_eq!(host.closed, 0);
}

#[test]
fn device_settings_start_usb_only_on_explicit_install_and_cancel_returns_there() {
    let card = card::Card::new();
    let mut host = HostPort::default();
    let mut screen = Panel::default();
    let mut reader = Reader::open(&card.0, &mut host).unwrap();
    reader.start(&mut screen).unwrap();
    for event in [MENU[0], tap(240, 424)] {
        reader.step(&mut screen, event, &mut host).unwrap();
        assert!(!host.active);
    }
    let device_screen = screen.pixels;
    reader.step(&mut screen, tap(240, 230), &mut host).unwrap();
    assert!(!host.active && !reader.usb_active());
    reader.step(&mut screen, tap(240, 724), &mut host).unwrap();
    assert!(host.active && reader.usb_active());
    reader.step(&mut screen, BACK, &mut host).unwrap();
    assert_eq!(host.closed, 1);
    assert!(!host.active && !reader.usb_active());
    assert_eq!(screen.pixels, device_screen);
}

#[test]
fn device_choices_survive_restart_without_entering_transfer_mode() {
    let card = card::Card::new();
    let mut host = HostPort::default();
    let mut screen = Panel::default();
    let mut reader = Reader::open(&card.0, &mut host).unwrap();
    reader.start(&mut screen).unwrap();
    assert_eq!((reader.sleep_minutes(), reader.refresh_pages()), (15, 6));
    for event in [
        MENU[0],
        tap(240, 424),
        tap(240, 278),
        tap(240, 404),
        tap(240, 426),
        tap(240, 317),
        tap(240, 500),
        tap(240, 230),
        tap(240, 648),
        tap(240, 230),
        BACK,
        BACK,
        tap(240, 722),
        BACK,
    ] {
        reader.step(&mut screen, event, &mut host).unwrap();
        assert!(!host.active);
    }
    drop(reader);
    let reader = Reader::open(&card.0, &mut host).unwrap();
    assert_eq!((reader.sleep_minutes(), reader.refresh_pages()), (0, 12));
    assert_eq!(
        fs::read_to_string(card.0.join("Sinopia/x4device.txt")).unwrap(),
        "v2 0 12 true cover\n"
    );
    assert_eq!(host.closed, 0);
}

#[test]
fn drive_needs_explicit_selection_and_reopens_the_edited_card() {
    for select in [tap(240, 620), Input::Reader(Event::Button(Button::Middle))] {
        let card = card::Card::new();
        let mut host = HostPort {
            drive: true,
            ..Default::default()
        };
        let mut screen = Panel::default();
        let mut reader = Reader::open(&card.0, &mut host).unwrap();
        reader.start(&mut screen).unwrap();
        for event in [
            MENU[0],
            tap(240, 424),
            tap(240, 230),
            tap(240, 230),
            BACK,
            tap(240, 230),
        ] {
            reader.step(&mut screen, event, &mut host).unwrap();
            assert!(!host.active && !reader.drive_requested());
        }
        assert!(!reader.step(&mut screen, select, &mut host).unwrap());
        assert!(reader.drive_requested());
        assert!(!reader.step(&mut screen, tap(240, 724), &mut host).unwrap());
        assert!(!host.active && !reader.usb_active());
        screen
            .present(&reader.into_drive_screen().unwrap())
            .unwrap();
        fs::write(card.0.join("clock.epub"), card::EPUB).unwrap();
        let mut after = Reader::open(&card.0, &mut host).unwrap();
        after.start(&mut screen).unwrap();
        assert!(!after.drive_requested());
        // A cold start defers scanning until the user opens Library.
        after.step(&mut screen, tap(128, 646), &mut host).unwrap();
        assert_eq!(after.app().session().shelf().unwrap().books().len(), 1);
    }
}

#[test]
fn drive_refuses_a_failed_book_checkpoint_and_preserves_the_saved_page() {
    for blocked in [true, false] {
        let card = card::Card::new();
        fs::write(card.0.join("clock.epub"), card::EPUB).unwrap();
        let mut host = HostPort {
            drive: true,
            ..Default::default()
        };
        let mut screen = Panel::default();
        let mut reader = Reader::open(&card.0, &mut host).unwrap();
        reader.start(&mut screen).unwrap();
        for event in [tap(128, 646), tap(120, 180), tap(430, 400)] {
            reader.step(&mut screen, event, &mut host).unwrap();
        }
        assert!(reader.reading());
        let place = reader.app().session().displayed().unwrap();
        for event in [Input::Home, MENU[0], tap(240, 424), tap(240, 230)] {
            reader.step(&mut screen, event, &mut host).unwrap();
        }
        if blocked {
            fs::rename(card.0.join("Sinopia"), card.0.join("original")).unwrap();
            fs::write(card.0.join("Sinopia"), b"blocked").unwrap();
        }
        reader.step(&mut screen, tap(240, 620), &mut host).unwrap();
        assert_eq!(reader.drive_requested(), !blocked);
        assert!(!host.active);
        if !blocked {
            reader.into_drive_screen().unwrap();
            let mut after = Reader::open(&card.0, &mut host).unwrap();
            after.start(&mut screen).unwrap();
            assert_eq!(after.app().session().displayed(), Some(place));
        }
    }
}
