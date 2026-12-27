//! Integrated X4 settings and per-book typography on a virtual card.
#![cfg(all(feature = "sdcard", not(target_os = "espidf")))]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use sinopia_core::{Display, Frame, Input as Page, touch::Gesture};
use sinopia_esp32::{
    checksum,
    waveshare::Button,
    x4::{
        Event,
        daily::{Host, Input, Reader},
    },
};
use std::{fs, io, path::Path};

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
struct Panel(u32);

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.0 = checksum(frame);
        Ok(())
    }
}

const SELECT: Input = Input::Reader(Event::Button(Button::Middle));
const NEXT: Input = Input::Reader(Event::Button(Button::Page(Page::Next)));
fn tap(x: u16, y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(x, y)))
}

fn boot<'a>(root: &'a Path, panel: &mut Panel) -> Reader<'a> {
    let mut reader = Reader::open(root, &mut Offline).unwrap();
    reader.start(panel).unwrap();
    reader
}

fn send(reader: &mut Reader<'_>, panel: &mut Panel, input: Input) {
    assert!(!reader.step(panel, input, &mut Offline).unwrap());
}

#[test]
fn installed_face_and_overrides_follow_the_passage_after_restart() {
    let card = card::Card::new();
    let root = &card.0;
    fs::write(root.join("clock.epub"), card::EPUB).unwrap();
    let fonts = root.join("Sinopia/Fonts");
    fs::create_dir_all(&fonts).unwrap();
    // Give the fixture a distinct file identity without changing glyphs.
    let mut ttf = sinopia_fonts::SANS.to_vec();
    ttf.extend_from_slice(&[0; 4]);
    fs::write(fonts.join("Reader.ttf"), ttf).unwrap();
    let mut panel = Panel::default();
    let mut reader = boot(root, &mut panel);
    let home = tap(388, 714);
    let defaults = tap(240, 126);
    let apply = tap(340, 748);
    let footer_edge = tap(450, 770);
    let face = tap(240, 160);
    let align = tap(380, 480);
    let margin = tap(420, 416);
    let book = tap(388, 475);
    let resume = tap(240, 432);
    // No book is needed to set the global style.
    for input in [
        home,
        defaults,
        tap(386, 544), // Quiet page by default.
        face,
        tap(240, 278),
        align,
        apply,
        Input::Home,
        SELECT,
        SELECT,
        NEXT,
    ] {
        send(&mut reader, &mut panel, input);
    }
    let session = reader.app().session();
    assert!(reader.is_page_turn(footer_edge));
    let anchor = session.displayed().unwrap();
    let initial = session.screen().settings();
    assert_eq!(initial.font, 2);
    assert!(session.reader().justified());
    let turns = session.tools().totals().turns;
    for input in [SELECT, book, tap(240, 544), tap(240, 480), margin, apply] {
        send(&mut reader, &mut panel, input);
    }
    assert!(!reader.is_page_turn(footer_edge));
    let changed = reader.app().session().screen().settings();
    assert_eq!(changed.style.margin, initial.style.margin + 1);
    assert!(!reader.app().session().reader().justified());
    assert!(reader.step(&mut panel, Input::Sleep, &mut Offline).unwrap());
    drop(reader);
    let mut reader = boot(root, &mut panel);
    assert_eq!(reader.app().session().screen().settings(), changed);
    assert!(!reader.is_page_turn(footer_edge));
    for input in [
        Input::Home,
        home,
        defaults,
        margin,
        margin,
        apply,
        Input::Home,
        resume,
    ] {
        send(&mut reader, &mut panel, input);
    }
    assert_eq!(reader.app().session().screen().settings(), changed);
    for input in [SELECT, book, tap(240, 672)] {
        send(&mut reader, &mut panel, input);
    }
    assert!(reader.is_page_turn(footer_edge));
    assert!(reader.app().session().reader().justified());
    assert_eq!(
        reader.app().session().screen().settings().style.margin,
        initial.style.margin + 2
    );
    for input in [
        Input::Home,
        home,
        defaults,
        margin,
        apply,
        Input::Home,
        resume,
    ] {
        send(&mut reader, &mut panel, input);
    }
    let session = reader.app().session();
    assert_eq!(
        session.screen().settings().style.margin,
        initial.style.margin + 3
    );
    assert_eq!(session.displayed(), Some(anchor));
    assert_eq!(session.screen().anchor(), anchor);
    assert_eq!(session.tools().totals().turns, turns);
    assert!(reader.reading());
}
