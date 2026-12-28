//! X4 settings and reading controls on disposable, offline cards.
#![cfg(all(feature = "sdcard", not(target_os = "espidf")))]
#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use sinopia_core::{
    Display, Frame, Input as Page,
    touch::{Direction, Gesture},
};
use sinopia_esp32::{
    checksum,
    waveshare::Button,
    x4::{
        Event,
        daily::{Host, Input, Reader},
    },
};
use std::{fs, io, path::Path};

const SETTINGS: Input = tap(350, 650);
const DEVICE: Input = tap(240, 424);
const ZONES: Input = tap(240, 550);
const NORMAL: Input = tap(240, 143);
const REVERSE: Input = tap(240, 230);
const FORWARD: Input = tap(240, 317);
const SELECT: Input = Input::Reader(Event::Button(Button::Middle));
const NEXT: Input = Input::Reader(Event::Button(Button::Page(Page::Next)));
const PREV: Input = Input::Reader(Event::Button(Button::Page(Page::Previous)));
const BACK: Input = Input::Reader(Event::Button(Button::HoldMiddle));

const fn tap(x: u16, y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(x, y)))
}

struct Offline;
impl Host for Offline {
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}

#[derive(Default)]
struct Panel {
    crc: u32,
    updates: usize,
}
impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(frame.pixels().len(), 48_000);
        self.crc = checksum(frame);
        self.updates += 1;
        Ok(())
    }
}

impl Panel {
    fn open<'a>(&mut self, root: &'a Path) -> Reader<'a> {
        let mut reader = Reader::open(root, &mut Offline).unwrap();
        reader.start(self).unwrap();
        reader
    }

    fn press(&mut self, reader: &mut Reader<'_>, inputs: &[Input]) {
        for &input in inputs {
            assert!(!reader.step(self, input, &mut Offline).unwrap());
        }
    }
}

#[test]
fn keys_touch_and_reboot_share_the_same_choice_without_a_book() {
    let card = card::Card::new();
    let file = card.0.join("Sinopia/x4zones.txt");
    let mut panel = Panel::default();
    let mut reader = panel.open(&card.0);
    // Home starts on Library. Reach Device & USB, then Tap zones with just the page buttons.
    panel.press(&mut reader, &[NEXT, SELECT]);
    let before = panel.updates;
    panel.press(&mut reader, &[tap(240, 623), tap(240, 684), tap(456, 654)]);
    assert_eq!(panel.updates, before);
    panel.press(
        &mut reader,
        &[
            NEXT, NEXT, NEXT, NEXT, SELECT, NEXT, NEXT, NEXT, NEXT, NEXT, SELECT,
        ],
    );
    let normal = panel.crc;
    panel.press(&mut reader, &[NEXT, BACK]);
    assert!(!file.exists());
    panel.press(&mut reader, &[ZONES]);
    assert_eq!(panel.crc, normal);
    panel.press(&mut reader, &[NEXT, SELECT]);
    let reversed = panel.crc;
    assert_ne!(reversed, normal);
    assert_eq!(fs::read(&file).unwrap(), b"v1 reversed\n");
    let before = panel.updates;
    panel.press(&mut reader, &[SELECT, REVERSE]);
    assert_eq!(panel.updates, before);
    assert!(!file.with_extension("bak").exists());
    drop(reader);

    let mut reader = panel.open(&card.0);
    panel.press(&mut reader, &[SETTINGS, DEVICE, ZONES]);
    assert_eq!(panel.crc, reversed);
    panel.press(&mut reader, &[FORWARD]);
    assert_eq!(fs::read(&file).unwrap(), b"v1 forward\n");
    assert_eq!(
        fs::read(file.with_extension("bak")).unwrap(),
        b"v1 reversed\n"
    );
    panel.press(&mut reader, &[NEXT, NORMAL]); // Tap while Back has key focus.
    assert_eq!(panel.crc, normal);
    assert_eq!(fs::read(&file).unwrap(), b"v1 normal\n");
}

#[test]
fn interrupted_rotation_and_failed_save_preserve_last_committed_choice() {
    let card = card::Card::new();
    let file = card.0.join("Sinopia/x4zones.txt");
    fs::create_dir(file.parent().unwrap()).unwrap();
    let stage = file.with_extension("new");
    let backup = file.with_extension("bak");
    fs::write(&backup, b"v1 reversed\n").unwrap();
    fs::write(&stage, b"v1 forward\n").unwrap();
    let mut panel = Panel::default();
    let mut reader = panel.open(&card.0);
    panel.press(&mut reader, &[SETTINGS, DEVICE, ZONES, REVERSE]);
    assert!(!file.exists());
    let recovered = panel.crc;
    drop(reader);
    fs::write(&file, b"v1 normal").unwrap(); // Missing terminator.
    fs::remove_file(&stage).unwrap();
    fs::create_dir(&stage).unwrap();
    let mut reader = panel.open(&card.0);
    panel.press(&mut reader, &[SETTINGS, DEVICE, ZONES]);
    assert_eq!(panel.crc, recovered);
    panel.press(&mut reader, &[FORWARD]);
    assert_ne!(panel.crc, recovered);
    panel.press(&mut reader, &[tap(240, 724), ZONES]);
    assert_eq!(panel.crc, recovered);
    assert_eq!(fs::read(&backup).unwrap(), b"v1 reversed\n");
    fs::remove_dir(&stage).unwrap();
    panel.press(&mut reader, &[FORWARD]);
    assert_eq!(fs::read(&file).unwrap(), b"v1 forward\n");
    assert_eq!(fs::read(&backup).unwrap(), b"v1 reversed\n");
    drop(reader);
    fs::write(&file, [b'x'; 65]).unwrap();
    fs::write(&backup, b"v2 reversed\n").unwrap();
    let mut reader = panel.open(&card.0);
    panel.press(&mut reader, &[SETTINGS, DEVICE, ZONES, NORMAL]);
    assert_eq!(fs::read(&file).unwrap(), [b'x'; 65]);
    panel.press(&mut reader, &[NEXT, SELECT]);
    assert_eq!(fs::read(&file).unwrap(), b"v1 reversed\n");
}

#[test]
fn changing_zones_preserves_passage_lookup_swipes_and_physical_keys() {
    let card = card::Card::new();
    fs::write(card.0.join("clock.epub"), card::EPUB).unwrap();
    let mut panel = Panel::default();
    let mut reader = panel.open(&card.0);
    panel.press(&mut reader, &[SELECT, SELECT, NEXT]);
    let session = reader.app().session();
    let anchor = session.displayed().unwrap();
    assert!(session.reader().page_text().starts_with("The Green Buoy"));
    let turns = session.tools().totals().turns;
    let resume = tap(240, 438);
    panel.press(
        &mut reader,
        &[
            Input::Home,
            SETTINGS,
            DEVICE,
            ZONES,
            REVERSE,
            BACK,
            BACK,
            BACK,
            resume,
        ],
    );
    assert!(reader.reading());
    assert_eq!(reader.app().session().displayed(), Some(anchor));
    let hold = Input::Reader(Event::Touch(Gesture::Hold(110, 50)));
    panel.press(&mut reader, &[hold]);
    assert!(reader.selecting());
    panel.press(&mut reader, &[tap(75, 120)]);
    assert!(reader.app().session().tools().active());
    panel.press(&mut reader, &[BACK, tap(240, 400)]);
    assert!(!reader.reading());
    panel.press(&mut reader, &[BACK]);
    assert!(reader.reading());
    assert_eq!(reader.app().session().tools().totals().turns, turns);
    for (back, next) in [
        (PREV, NEXT),
        (
            Input::Reader(Event::Touch(Gesture::Swipe(Direction::Right))),
            Input::Reader(Event::Touch(Gesture::Swipe(Direction::Left))),
        ),
    ] {
        panel.press(&mut reader, &[back]);
        assert!(reader.app().session().reader().is_first());
        panel.press(&mut reader, &[next]);
        assert_eq!(reader.app().session().displayed(), Some(anchor));
    }
    assert_eq!(reader.app().session().tools().totals().turns, turns + 4);
}

#[test]
fn settings_before_first_open_persist_without_changing_the_reading_anchor() {
    let card = card::Card::new();
    fs::write(card.0.join("clock.epub"), card::EPUB).unwrap();
    let mut panel = Panel::default();
    let mut reader = panel.open(&card.0);
    // Choose Compact list and turn off long-press lookup, then leave via
    // the header. No book or network operation is required.
    let dictionary = tap(230, 270);
    let library = tap(220, 198);
    let home = tap(65, 44);
    panel.press(
        &mut reader,
        &[
            SETTINGS,
            library,
            tap(240, 317),
            dictionary,
            tap(240, 230),
            home,
        ],
    );
    assert!(!card.0.join("Sinopia/last.id").exists());
    assert_eq!(
        fs::read_to_string(card.0.join("Sinopia/x4view.txt")).unwrap(),
        "v1 compact card\n"
    );
    panel.press(&mut reader, &[SELECT, SELECT, NEXT]);
    let anchor = reader.app().session().displayed().unwrap();
    assert!(reader.step(&mut panel, Input::Sleep, &mut Offline).unwrap());
    drop(reader);
    let mut reader = panel.open(&card.0);
    let hold = Input::Reader(Event::Touch(Gesture::Hold(110, 50)));
    let count = panel.updates;
    panel.press(&mut reader, &[hold]);
    assert_eq!(count, panel.updates);
    assert!(reader.reading());
    panel.press(
        &mut reader,
        &[
            Input::Home,
            SETTINGS,
            dictionary,
            tap(240, 143),
            home,
            tap(240, 438),
            hold,
        ],
    );
    assert!(reader.selecting());
    panel.press(&mut reader, &[tap(75, 120)]);
    assert!(reader.app().session().tools().active());
    assert_eq!(reader.app().session().displayed(), Some(anchor));
}
