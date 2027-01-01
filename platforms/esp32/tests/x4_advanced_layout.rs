//! Daily reader with a disposable mounted card. No worker or real device.
#![cfg(all(feature = "sdcard", not(target_os = "espidf")))]
#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use sinopia_core::{
    Display, Frame, IndentMode, Input as Page, LayoutOptions, ReadingPosition, touch::Gesture,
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
const ADVANCED: Input = tap(240, 608);
const BOOK: Input = tap(388, 475);
const APPLY: Input = tap(340, 748);
const DONE: Input = tap(340, 748);
const CANCEL: Input = tap(110, 748);
const SETTINGS: Input = tap(388, 714);
const DEFAULTS: Input = tap(240, 126);

const fn tap(x: u16, y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(x, y)))
}

fn boot<'a>(root: &'a Path, panel: &mut Panel) -> Reader<'a> {
    let mut reader = Reader::open(root, &mut Offline).unwrap();
    reader.start(panel).unwrap();
    reader
}
fn send(reader: &mut Reader<'_>, panel: &mut Panel, inputs: &[Input]) {
    for &input in inputs {
        assert!(!reader.step(panel, input, &mut Offline).unwrap());
    }
}

fn check(reader: &Reader<'_>, anchor: ReadingPosition, layout: LayoutOptions) {
    assert!(reader.reading());
    let session = reader.app().session();
    assert_eq!(session.displayed(), Some(anchor));
    assert_eq!(session.screen().anchor(), anchor);
    assert_eq!(session.tools().totals().turns, 1);
    assert_eq!(session.reader().layout_options(), layout);
    assert!(session.reader().justified());
}

#[test]
fn cancelling_advanced_settings_preserves_the_page_and_never_saves_a_draft() {
    let card = card::Card::new();
    fs::write(card.0.join("clock.epub"), card::EPUB).unwrap();
    let mut panel = Panel::default();
    let mut reader = boot(&card.0, &mut panel);
    send(&mut reader, &mut panel, &[SELECT, SELECT, NEXT]);
    let page = panel.0;
    let anchor = reader.app().session().displayed().unwrap();
    send(&mut reader, &mut panel, &[SELECT, BOOK, ADVANCED]);
    let paused = reader.app().session().tools().totals();
    send(
        &mut reader,
        &mut panel,
        &[
            NEXT,
            tap(420, 512),
            tap(240, 576),
            tap(420, 448),
            tap(240, 640),
            DONE,
        ],
    );
    assert_eq!(reader.app().session().tools().totals(), paused);
    send(&mut reader, &mut panel, &[CANCEL]);
    assert_eq!(panel.0, page);
    assert!(reader.reading());
    let session = reader.app().session();
    assert_eq!(session.displayed(), Some(anchor));
    assert_eq!(session.tools().totals().turns, 1);
    assert!(session.reader().justified());
    assert_eq!(
        session.reader().layout_options(),
        LayoutOptions {
            hyphenate: true,
            indent_mode: IndentMode::Auto,
            ..LayoutOptions::default()
        }
    );
    assert!(!card.0.join("Sinopia/appearance").exists());
}

#[test]
fn advanced_defaults_override_and_reset_survive_cold_wake_at_the_same_byte() {
    let card = card::Card::new();
    let root = &card.0;
    fs::write(root.join("clock.epub"), card::EPUB).unwrap();
    let mut panel = Panel::default();
    let mut reader = boot(root, &mut panel);
    send(
        &mut reader,
        &mut panel,
        &[
            SETTINGS,
            DEFAULTS,
            tap(380, 480),
            ADVANCED,
            tap(420, 384),
            tap(420, 448),
            tap(420, 576),
            DONE,
            APPLY,
            Input::Home,
            SELECT,
            SELECT,
            NEXT,
        ],
    );
    let session = reader.app().session();
    let anchor = session.displayed().unwrap();
    let margin = session.screen().settings().style.margin;
    let position = root.join(format!("Sinopia/{}.position", session.reader().book_id()));
    let saved = fs::read(&position).unwrap();
    let previous = fs::read(position.with_extension("bak")).ok();
    let global = LayoutOptions {
        paragraph_gap: 1,
        indent: 0,
        indent_mode: IndentMode::Fixed,
        hyphenate: true,
        ..Default::default()
    };
    check(&reader, anchor, global);
    let original = panel.0;
    send(
        &mut reader,
        &mut panel,
        &[
            SELECT,
            BOOK,
            ADVANCED,
            tap(420, 128),
            tap(240, 192),
            tap(420, 256),
            tap(240, 320),
            tap(420, 512),
            tap(240, 640),
            tap(240, 448),
            DONE,
            APPLY,
        ],
    );
    let custom = LayoutOptions {
        left: Some(margin + 1),
        right: Some(margin - 1),
        top: Some(margin + 1),
        bottom: Some(margin - 1),
        bold: true,
        ignore_publisher_spacing: true,
        indent_mode: IndentMode::Auto,
        ..global
    };
    check(&reader, anchor, custom);
    let changed = panel.0;
    assert_ne!(changed, original);
    assert!(reader.step(&mut panel, Input::Sleep, &mut Offline).unwrap());
    drop(reader);
    let mut reader = boot(root, &mut panel);
    check(&reader, anchor, custom);
    assert_eq!(panel.0, changed);
    send(
        &mut reader,
        &mut panel,
        &[
            Input::Home,
            SETTINGS,
            DEFAULTS,
            ADVANCED,
            tap(420, 448),
            DONE,
            APPLY,
            Input::Home,
            tap(240, 432),
        ],
    );
    check(&reader, anchor, custom);
    send(&mut reader, &mut panel, &[SELECT, BOOK, tap(240, 672)]);
    let updated = LayoutOptions {
        indent: 1,
        ..global
    };
    check(&reader, anchor, updated);
    assert!(reader.step(&mut panel, Input::Sleep, &mut Offline).unwrap());
    drop(reader);
    let mut reader = boot(root, &mut panel);
    check(&reader, anchor, updated);
    assert_eq!(fs::read(&position).unwrap(), saved);
    assert_eq!(fs::read(position.with_extension("bak")).ok(), previous);
    send(&mut reader, &mut panel, &[NEXT]);
    assert_eq!(reader.app().session().tools().totals().turns, 2);
}
