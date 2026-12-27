#![cfg(feature = "sdcard")]
#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use sinopia_core::{Display, Frame, touch::Gesture};
use sinopia_esp32::{
    checksum,
    x4::{
        Event,
        daily::{Host, Input, Reader},
        light,
    },
};
use std::{fs, io};

#[test]
fn frontlight_uses_only_sinopia_and_recovers_previous_complete_mix() {
    let card = card::Card::new();
    let root = &card.0;
    assert_eq!(light::load(root).unwrap(), (0, 50));
    assert!(light::save(root, (101, 0)).is_err());
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    light::save(root, (100, 0)).unwrap();
    light::save(root, (5, 90)).unwrap();
    assert_eq!(light::load(root).unwrap(), (5, 90));
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    let path = root.join("Sinopia/frontlight.txt");
    fs::write(path.with_extension("new"), "v1 99 99\n").unwrap();
    for broken in [
        "v1 5 9",
        "v1 101 40\n",
        "v1 3 200\n",
        "v2 40 90\n",
        &"9".repeat(65),
    ] {
        fs::write(&path, broken).unwrap();
        assert_eq!(light::load(root).unwrap(), (100, 0));
    }
}

#[derive(Default)]
struct Lamp {
    calls: Vec<(u8, u8)>,
    fail: bool,
}

impl Host for Lamp {
    fn light(&mut self, brightness: u8, warmth: u8) -> io::Result<()> {
        self.calls.push((brightness, warmth));
        if self.fail {
            return Err(io::ErrorKind::NotConnected.into());
        }
        Ok(())
    }

    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}

#[derive(Default)]
struct Panel {
    frames: usize,
    pixels: u32,
}

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.frames += 1;
        self.pixels = checksum(frame);
        Ok(())
    }
}

#[test]
fn frontlight_shortcut_preserves_the_page_and_uses_the_live_settings() {
    let card = card::Card::new();
    let root = &card.0;
    fs::write(root.join("clock.epub"), card::EPUB).unwrap();
    light::save(root, (0, 80)).unwrap();
    fs::write(root.join("Sinopia/last.id"), "9ad7e5a436520384").unwrap();
    let mut lamp = Lamp::default();
    let mut panel = Panel::default();
    let mut reader = Reader::open(root, &mut lamp).unwrap();
    reader.start(&mut panel).unwrap();
    assert!(reader.reading());
    let anchor = reader.app().session().displayed().unwrap();
    let turns = reader.app().session().tools().totals().turns;
    let page = (panel.frames, panel.pixels);

    lamp.calls.clear();
    lamp.fail = true;
    reader
        .step(&mut panel, Input::FrontlightOn, &mut lamp)
        .unwrap();
    assert_eq!(reader.levels(), (0, 80));
    lamp.fail = false;
    for _ in 0..2 {
        reader
            .step(&mut panel, Input::FrontlightOn, &mut lamp)
            .unwrap();
    }
    assert_eq!(lamp.calls, [(35, 80), (35, 80)]);
    assert_eq!(reader.levels(), (35, 80));
    assert_eq!(light::load(root).unwrap(), (0, 80));
    assert_eq!((panel.frames, panel.pixels), page);
    assert!(reader.reading());
    assert_eq!(reader.app().session().displayed(), Some(anchor));
    assert_eq!(reader.app().session().tools().totals().turns, turns);

    let tap = |x, y| Input::Reader(Event::Touch(Gesture::Tap(x, y)));
    reader.step(&mut panel, Input::Settings, &mut lamp).unwrap();
    reader.step(&mut panel, tap(264, 510), &mut lamp).unwrap(); // Brightness 60%
    for _ in 0..2 {
        reader.step(&mut panel, tap(120, 740), &mut lamp).unwrap();
    }
    let lit_panel = panel.pixels;
    reader.step(&mut panel, tap(120, 740), &mut lamp).unwrap(); // Off
    assert_ne!(panel.pixels, lit_panel);
    assert_eq!(reader.levels(), (0, 80));
    reader
        .step(&mut panel, Input::FrontlightOn, &mut lamp)
        .unwrap();
    assert_eq!(reader.levels(), (60, 80));
    // The Frontlight panel remains open and now shows the restored level.
    assert_eq!(panel.pixels, lit_panel);
    reader.step(&mut panel, tap(120, 740), &mut lamp).unwrap();
    assert_eq!(reader.levels(), (0, 80));
    reader.step(&mut panel, Input::Settings, &mut lamp).unwrap();
    reader
        .step(&mut panel, Input::FrontlightOn, &mut lamp)
        .unwrap();
    assert!(reader.reading());
    assert_eq!(panel.pixels, page.1);
    assert!(reader.step(&mut panel, Input::Sleep, &mut lamp).unwrap());
    assert_eq!(light::load(root).unwrap(), (60, 80));
}
