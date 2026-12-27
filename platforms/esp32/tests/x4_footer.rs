//! A synthetic gauge exercising the mounted daily reader and retained page.
#![cfg(feature = "sdcard")]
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
use std::{fs, io};

#[derive(Default)]
struct Panel {
    frames: usize,
    body: u32,
    page: u32,
}
impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.frames += 1;
        self.body = crc32fast::hash(&frame.pixels()[..752 * frame.stride()]);
        self.page = checksum(frame);
        Ok(())
    }
}

#[derive(Default)]
struct Gauge(usize);
impl Host for Gauge {
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        self.0 += 1;
        match self.0 {
            1 => Some((80, false)),
            2 => Some((77, true)),
            _ => None,
        }
    }
}
fn tap(x: u16, y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(x, y)))
}

#[test]
fn quiet_hides_only_the_footer_and_restores_edge_taps_across_wake() {
    let card = card::Card::new();
    fs::write(card.0.join("book.epub"), card::EPUB).unwrap();
    let mut gauge = Gauge::default();
    let mut panel = Panel::default();
    let mut reader = Reader::open(&card.0, &mut gauge).unwrap();
    reader.start(&mut panel).unwrap();
    let select = Input::Reader(Event::Button(Button::Middle));
    let edit = tap(388, 475);
    let quiet = tap(386, 544);
    let edge = tap(450, 775);
    for input in [select, select, tap(450, 400)] {
        reader.step(&mut panel, input, &mut gauge).unwrap();
    }
    assert!(reader.reading());
    let anchor = reader.app().session().displayed().unwrap();
    let (body, original) = (panel.body, panel.page);
    assert!(!reader.is_page_turn(edge));
    for input in [select, edit, quiet, tap(110, 748)] {
        reader.step(&mut panel, input, &mut gauge).unwrap();
    }
    assert_eq!(panel.page, original);
    assert!(!card.0.join("Sinopia/appearance").exists());
    for input in [select, edit, quiet, tap(340, 748)] {
        reader.step(&mut panel, input, &mut gauge).unwrap();
    }
    assert!(reader.reading());
    assert!(reader.is_page_turn(edge));
    assert_eq!(reader.app().session().displayed(), Some(anchor));
    assert_eq!(reader.app().session().tools().totals().turns, 1);
    assert_eq!(panel.body, body);
    assert_ne!(panel.page, original);
    let quiet_page = panel.page;
    assert!(reader.step(&mut panel, Input::Sleep, &mut gauge).unwrap());
    drop(reader);
    let mut reader = Reader::open(&card.0, &mut gauge).unwrap();
    reader.start(&mut panel).unwrap();
    assert_eq!(panel.page, quiet_page);
    assert_eq!(reader.app().session().displayed(), Some(anchor));
    assert!(reader.is_page_turn(edge));
    for input in [Input::Settings, tap(350, 740)] {
        reader.step(&mut panel, input, &mut gauge).unwrap();
    }
    assert_eq!(panel.page, quiet_page);
    reader.step(&mut panel, edge, &mut gauge).unwrap();
    assert_eq!(reader.app().session().tools().totals().turns, 2);
    for input in [select, edit, tap(240, 672)] {
        reader.step(&mut panel, input, &mut gauge).unwrap();
    }
    assert!(reader.reading());
    assert!(!reader.is_page_turn(edge));
}

#[test]
fn gauge_updates_on_turn_and_settings_without_extra_paints_or_saves() {
    let card = card::Card::new();
    fs::write(card.0.join("book.epub"), card::EPUB).unwrap();
    let mut gauge = Gauge::default();
    let mut panel = Panel::default();
    let mut reader = Reader::open(&card.0, &mut gauge).unwrap();
    reader.start(&mut panel).unwrap();
    let select = Input::Reader(Event::Button(Button::Middle));
    for key in [select, select] {
        reader.step(&mut panel, key, &mut gauge).unwrap();
    }
    assert!(reader.reading());
    let (body, initial, frames) = (panel.body, panel.page, panel.frames);
    let prev = Input::Reader(Event::Button(Button::Page(Page::Previous)));
    for _ in 0..8 {
        reader.step(&mut panel, prev, &mut gauge).unwrap();
    }
    assert_eq!(panel.frames, frames);
    assert_eq!(gauge.0, 1);
    for turn in 1..=8 {
        let event = if turn % 2 == 1 { tap(450, 400) } else { prev };
        reader.step(&mut panel, event, &mut gauge).unwrap();
        assert_eq!(panel.frames, frames + turn);
        assert_eq!(gauge.0, 1 + turn / 8);
    }
    assert_eq!(body, panel.body);
    assert_ne!(initial, panel.page);
    let charged = panel.page;
    let path = card.0.join(format!(
        "Sinopia/{}.position",
        reader.app().session().reader().book_id()
    ));
    let saved = fs::read(&path).unwrap();
    for key in [Input::Settings, tap(350, 740)] {
        reader.step(&mut panel, key, &mut gauge).unwrap();
    }
    assert_eq!(gauge.0, 3);
    assert!(reader.reading());
    assert_eq!(body, panel.body);
    assert_ne!(charged, panel.page);
    assert_eq!(reader.app().session().tools().totals().turns, 8);
    assert_eq!(fs::read(path).unwrap(), saved);
}
