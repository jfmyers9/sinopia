//! Real mounted book, page turns and Home overlays. The panel is in memory.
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
struct Panel(u32);
impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.0 = checksum(frame);
        Ok(())
    }
}
struct Board(bool);
impl Host for Board {
    fn has_catalog(&self) -> bool {
        cfg!(feature = "catalog")
    }
    fn cover_memory_available(&self) -> bool {
        self.0
    }
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}
fn tap(x: u16, y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(x, y)))
}
const NEXT: Input = Input::Reader(Event::Button(Button::Page(Page::Next)));
fn cycle(data: &[u8], has_ram: bool) -> u32 {
    let card = card::Card::new();
    fs::write(card.0.join("shelf.epub"), data).unwrap();
    let mut board = Board(has_ram);
    let mut panel = Panel::default();
    let mut reader = Reader::open(&card.0, &mut board).unwrap();
    reader.start(&mut panel).unwrap();
    for key in [tap(128, 646), tap(240, 130), NEXT] {
        assert!(!reader.step(&mut panel, key, &mut board).unwrap());
    }
    let anchor = reader.app().session().displayed().unwrap();
    let page = panel.0;
    reader.step(&mut panel, Input::Home, &mut board).unwrap();
    let home = panel.0;
    let totals = reader.app().session().tools().totals();
    assert_eq!(totals.turns, 1);
    for touch in [true, false] {
        if touch {
            reader.step(&mut panel, tap(200, 432), &mut board).unwrap();
        } else {
            for key in [Button::Page(Page::Previous), Button::Middle] {
                reader
                    .step(&mut panel, Input::Reader(Event::Button(key)), &mut board)
                    .unwrap();
            }
        }
        let stats = panel.0;
        assert_ne!(stats, home);
        reader.step(&mut panel, tap(15, 735), &mut board).unwrap();
        assert_eq!(stats, panel.0);
        reader.step(&mut panel, tap(220, 724), &mut board).unwrap();
        assert_eq!(panel.0, home);
    }
    let after = reader.app().session().tools().totals();
    assert_eq!(
        (after.active_ms, after.turns),
        (totals.active_ms, totals.turns)
    );
    reader.step(&mut panel, tap(246, 520), &mut board).unwrap();
    assert!(reader.reading());
    assert_eq!(reader.app().session().displayed(), Some(anchor));
    assert_eq!(page, panel.0);
    home
}
#[test]
fn home_art_and_book_activity_preserve_the_acknowledged_page() {
    std::thread::Builder::new()
        .stack_size(if cfg!(debug_assertions) {
            2 << 20
        } else {
            48 << 10
        })
        .spawn(check_activity)
        .unwrap()
        .join()
        .unwrap();
}

fn check_activity() {
    let covered = include_bytes!("support/cover.epub");
    let art = cycle(covered, true);
    let fallback = cycle(covered, false);
    assert_ne!(art, fallback);
    cycle(card::EPUB, true);
}
