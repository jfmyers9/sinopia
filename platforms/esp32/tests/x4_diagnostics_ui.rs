//! Exercise the daily settings flow on disposable cards and a virtual USB port.
#![cfg(all(feature = "sdcard", not(target_os = "espidf")))]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use sinopia_core::{Display, Frame, Input as Direction, touch::Gesture};
use sinopia_esp32::{
    checksum,
    waveshare::Button,
    x4::{
        Event,
        daily::{Host, Input, Reader, UsbSerial},
    },
};
use std::{fs, io, path::Path};

const fn tap(x: u16, y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(x, y)))
}
const SETTINGS: Input = tap(350, 650);
const DEVICE: Input = tap(240, 424);
const DIAGNOSTICS: Input = tap(240, 758);
const RECORD: Input = tap(240, 143);
const EXPORT: Input = tap(240, 230);
const CLEAR: Input = tap(240, 317);
const CONFIRM: Input = tap(240, 230);
const CANCEL: Input = tap(240, 143);
const BACK: Input = Input::Reader(Event::Button(Button::HoldMiddle));
const SELECT: Input = Input::Reader(Event::Button(Button::Middle));
const NEXT: Input = Input::Reader(Event::Button(Button::Page(Direction::Next)));

#[derive(Default)]
struct Port {
    open: bool,
    starts: usize,
}

impl UsbSerial for Port {
    fn open(&mut self) -> io::Result<()> {
        assert!(!self.open);
        self.open = true;
        self.starts += 1;
        Ok(())
    }
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Ok(0)
    }
    fn send(&mut self, _: &[u8]) -> io::Result<()> {
        panic!("No host requested a transfer")
    }
    fn close(&mut self) {
        assert!(self.open);
        self.open = false;
    }
}
impl Host for Port {
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
    fn usb(&mut self) -> Option<&mut dyn UsbSerial> {
        Some(self)
    }
}

#[derive(Default)]
struct Panel {
    crc: u32,
    lost: bool,
    notice: bool,
    on: bool,
}
impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(frame.pixels().len(), 48_000);
        let ink = |y: usize| {
            frame.pixels()[(y - 15) * frame.stride()..(y + 15) * frame.stride()]
                .iter()
                .any(|&b| b != 255)
        };
        self.crc = checksum(frame);
        self.lost = ink(401);
        self.notice = ink(446);
        self.on = frame.gray_at(350, 143) == 0;
        Ok(())
    }
}

struct Trial<'a> {
    reader: Reader<'a>,
    screen: Panel,
    host: Port,
}
impl<'a> Trial<'a> {
    fn new(path: &'a Path) -> Self {
        let mut host = Port::default();
        let mut reader = Reader::open(path, &mut host).unwrap();
        let mut screen = Panel::default();
        reader.start(&mut screen).unwrap();
        Self {
            reader,
            screen,
            host,
        }
    }
    fn press(&mut self, keys: &[Input]) {
        for &key in keys {
            assert!(
                !self
                    .reader
                    .step(&mut self.screen, key, &mut self.host)
                    .unwrap()
            )
        }
    }
    fn check_recording(&self, on: bool) {
        assert_eq!(self.reader.diagnostics_enabled(), on);
        assert_eq!(self.screen.on, on);
    }
}

#[test]
fn touch_and_buttons_share_the_off_by_default_toggle_across_restarts() {
    let card = card::Card::new();
    let flag = card.0.join("Sinopia/x4diag.txt");
    let mut trial = Trial::new(&card.0);
    trial.press(&[SETTINGS, DEVICE]);
    let device = trial.screen.crc;
    trial.press(&[tap(240, 725)]); // Existing Storage shortcut.
    let storage = trial.screen.crc;
    trial.press(&[tap(70, 44)]);
    assert_eq!(trial.screen.crc, device);
    trial.press(&[DIAGNOSTICS]);
    let off = trial.screen.crc;
    assert_ne!(storage, off);
    trial.check_recording(false);
    assert!(!flag.exists());
    trial.press(&[tap(23, 143), tap(456, 143), tap(240, 185)]);
    assert_eq!(trial.screen.crc, off);
    trial.press(&[RECORD]);
    trial.check_recording(true);
    let on = trial.screen.crc;
    assert_ne!(off, on);
    assert_eq!(fs::read(&flag).unwrap(), b"on1\n");
    assert_eq!(trial.host.starts, 0);
    drop(trial);

    let mut trial = Trial::new(&card.0);
    trial.press(&[NEXT, SELECT]); // Settings from Home.
    trial.press(&[NEXT; 4]);
    trial.press(&[SELECT]);
    trial.press(&[NEXT; 8]);
    trial.press(&[SELECT]);
    assert_eq!(trial.screen.crc, on);
    trial.press(&[SELECT]);
    trial.check_recording(false);
    assert_eq!(trial.screen.crc, off);
    assert!(!flag.exists());
    trial.press(&[BACK]);
    assert_eq!(trial.screen.crc, device);
    assert!(!Trial::new(&card.0).reader.diagnostics_enabled());
}

#[test]
fn clearing_requires_confirmation_and_preserves_recording_and_unrelated_data() {
    let card = card::Card::new();
    let mut trial = Trial::new(&card.0);
    trial.press(&[SETTINGS, DEVICE, DIAGNOSTICS, RECORD]);
    let state = card.0.join("Sinopia");
    let history = state.join("x4log0.bin");
    let unrelated = state.join("unrelated.txt");
    fs::write(&unrelated, "untouched").unwrap();
    let recorded = fs::read(&history).unwrap();
    assert!(!recorded.is_empty());
    let menu = trial.screen.crc;
    for cancel in [CANCEL, tap(70, 44), BACK, SELECT] {
        trial.press(&[CLEAR, CLEAR]);
        assert_ne!(trial.screen.crc, menu);
        trial.press(&[cancel]);
        assert_eq!(trial.screen.crc, menu);
        assert_eq!(fs::read(&history).unwrap(), recorded);
    }
    trial.press(&[NEXT, NEXT, SELECT, NEXT, SELECT]);
    trial.check_recording(true);
    assert!(trial.screen.notice);
    assert!(!history.exists());
    assert_eq!(fs::read(state.join("x4diag.txt")).unwrap(), b"on1\n");
    trial.press(&[RECORD]);
    assert!(history.exists()); // Stopping writes a final event.
    trial.press(&[CLEAR, CONFIRM]);
    trial.check_recording(false);
    assert!(!history.exists());
    assert_eq!(fs::read_to_string(unrelated).unwrap(), "untouched");
    assert_eq!(trial.host.starts, 0);
}

#[test]
fn failed_toggle_and_lost_history_are_visible_and_recoverable() {
    let card = card::Card::new();
    let state = card.0.join("Sinopia");
    let blocked = state.join("x4diag.new");
    fs::create_dir_all(&blocked).unwrap();
    let mut trial = Trial::new(&card.0);
    trial.press(&[SETTINGS, DEVICE, DIAGNOSTICS, RECORD]);
    trial.check_recording(false);
    assert!(trial.screen.notice);
    assert!(!state.join("x4diag.txt").exists());
    fs::remove_dir(&blocked).unwrap();
    let segment = state.join("x4log0.bin");
    fs::create_dir(&segment).unwrap();
    trial.press(&[RECORD]);
    trial.check_recording(true);
    assert!(trial.screen.lost);
    trial.press(&[BACK, DIAGNOSTICS]);
    assert!(trial.screen.lost);
    assert!(!trial.screen.notice);
    trial.press(&[CLEAR, CONFIRM]);
    assert!(trial.screen.lost && trial.screen.notice);
    assert!(segment.is_dir());
    fs::remove_dir(segment).unwrap();
    trial.press(&[CLEAR, CONFIRM]);
    assert!(!trial.screen.lost && trial.screen.notice);
    trial.check_recording(true);
    // A failed stop must still show On and leave the on-card flag intact.
    fs::create_dir(&blocked).unwrap();
    trial.press(&[RECORD]);
    trial.check_recording(true);
    assert!(trial.screen.notice);
    assert_eq!(fs::read(state.join("x4diag.txt")).unwrap(), b"on1\n");
    fs::remove_dir(&blocked).unwrap();
    trial.press(&[RECORD]);
    trial.check_recording(false);
    assert!(!trial.screen.notice);
    assert_eq!(trial.host.starts, 0);
}

#[test]
fn export_opens_only_the_requested_virtual_transfer_and_never_enables_recording() {
    let card = card::Card::new();
    let mut trial = Trial::new(&card.0);
    trial.press(&[SETTINGS, DEVICE, DIAGNOSTICS]);
    assert_eq!(trial.host.starts, 0);
    trial.press(&[EXPORT]);
    assert!(trial.host.open && trial.reader.usb_active());
    trial.press(&[BACK]);
    assert!(!trial.host.open && !trial.reader.usb_active());
    assert_eq!(trial.host.starts, 1);
    assert!(!trial.reader.diagnostics_enabled());
    assert!(!card.0.join("Sinopia/x4diag.txt").exists());
}

#[test]
fn an_unreadable_history_does_not_open_a_port_or_disturb_a_book() {
    let card = card::Card::new();
    fs::write(card.0.join("book.epub"), card::EPUB).unwrap();
    let mut trial = Trial::new(&card.0);
    trial.press(&[SELECT, SELECT, NEXT]);
    let session = trial.reader.app().session();
    let position = session.displayed().unwrap();
    let turns = session.tools().totals().turns;
    let state = card.0.join("Sinopia");
    let progress = state.join(format!("{}.position", session.reader().book_id()));
    let saved = fs::read(&progress).unwrap();
    fs::create_dir(state.join("x4log1.bin")).unwrap();
    trial.press(&[Input::Home, SETTINGS, DEVICE, DIAGNOSTICS, NEXT, SELECT]);
    assert_eq!(trial.host.starts, 0);
    assert!(!trial.reader.usb_active());
    trial.press(&[BACK, Input::Home, tap(240, 438)]);
    assert!(trial.reader.reading());
    let session = trial.reader.app().session();
    assert_eq!(session.displayed(), Some(position));
    assert_eq!(session.tools().totals().turns, turns);
    assert_eq!(fs::read(progress).unwrap(), saved);
}
