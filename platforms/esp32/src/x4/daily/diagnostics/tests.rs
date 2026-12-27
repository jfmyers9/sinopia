use super::*;
use crate::{
    waveshare::Button,
    x4::{
        Event,
        daily::{Host, Input},
    },
};
use sinopia_core::{Display, Frame, Input as Direction, touch::Gesture};
use std::{format, string::String};

#[allow(dead_code)]
mod card {
    use crate as sinopia_esp32;
    use std::format;
    include!("../../../../tests/support/card.rs");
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

impl Display for Offline {
    type Error = io::Error;
    fn present(&mut self, _: &Frame) -> io::Result<()> {
        Ok(())
    }
}

fn start(root: &Path) -> Reader<'_> {
    let mut reader = Reader::open(root, &mut Offline).unwrap();
    reader.start(&mut Offline).unwrap();
    reader
}

fn input(reader: &mut Reader<'_>, key: Input) -> bool {
    reader.step(&mut Offline, key, &mut Offline).unwrap()
}

fn tap(x: u16, y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(x, y)))
}

const NEXT: Input = Input::Reader(Event::Button(Button::Page(Direction::Next)));

#[test]
fn disabled_or_torn_consent_is_silent_even_with_a_damaged_history() {
    let card = card::Card::new();
    let root = &card.0;
    let mut log = Log::open(root);
    log.record(root, Kind::Boot, [1, 2, 3, 4]);
    log.flush(root);
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    let state = root.join("Sinopia");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("x4diag.new"), b"on1\n").unwrap();
    fs::create_dir(state.join("x4log0.bin")).unwrap();
    for flag in ["", "on1", "on1\nmore", "off\n"] {
        fs::write(state.join(FLAG), flag).unwrap();
        let mut reader = start(root);
        assert!(!reader.diagnostics_enabled());
        assert!(input(&mut reader, Input::Sleep));
        reader.into_sleep_screen(&Offline);
        assert!(!state.join("x4log1.bin").exists());
    }
}

#[test]
fn bounded_snapshot_includes_ram_without_forcing_a_write_and_stop_survives_restart() {
    let card = card::Card::new();
    let root = &card.0;
    let mut log = Log::open(root);
    log.set_enabled(root, true).unwrap();
    assert!(Log::open(root).enabled);
    let used = allocation_counter::measure(|| {
        for i in 0..(CAPACITY + BATCH - 1) {
            log.record(root, Kind::Turn, [i as u32, 42, 1, 0]);
        }
        let csv = String::from_utf8(log.export(root).unwrap()).unwrap();
        assert_eq!(csv.lines().count(), CAPACITY + 1);
        assert!(csv.lines().nth(1).unwrap().ends_with(",Turn,31,42,1,0"));
        assert!(csv.ends_with(",Turn,286,42,1,0\n"));
    });
    std::eprintln!(
        "diagnostic history and export host peak {} bytes",
        used.bytes_max
    );
    assert!(used.bytes_max < 32 * 1024);
    assert_eq!(used.bytes_current, 0);
    assert_eq!(store::load(root).unwrap().last().unwrap().values[0], 255);
    log.set_enabled(root, false).unwrap();
    let mut log = Log::open(root);
    assert!(!log.enabled);
    log.record(root, Kind::Turn, [999; 4]);
    assert!(log.export(root).unwrap().ends_with(b",Recording,0,0,0,0\n"));
    log.clear(root).unwrap();
    assert_eq!(log.export(root).unwrap(), b"elapsed_ms,event,a,b,c,d\n");
}

#[test]
fn recoverable_position_error_and_cover_failures_exclude_personal_data() {
    let card = card::Card::new();
    let root = &card.0;
    fs::write(root.join("private-title.epub"), card::EPUB).unwrap();
    let mut reader = start(root);
    reader.diagnostics.set_enabled(root, true).unwrap();
    for action in [tap(128, 646), tap(120, 180), Input::Home, tap(240, 438)] {
        assert!(!input(&mut reader, action));
    }
    let session = reader.app().session();
    let book = session.reader().book_id();
    let path = root.join(format!("Sinopia/{book}.new"));
    fs::create_dir(&path).unwrap();
    assert!(!input(&mut reader, NEXT));
    let position = reader.app().session().displayed().unwrap();
    assert!(!input(&mut reader, Input::Sleep));
    fs::remove_dir(path).unwrap();
    assert!(input(&mut reader, Input::Sleep));
    reader.into_sleep_screen(&Offline);
    let reader = start(root);
    assert_eq!(reader.app().session().displayed(), Some(position));
    let csv = String::from_utf8(reader.diagnostics.export(root).unwrap()).unwrap();
    for row in [
        ",SaveFailed,1,",
        ",SaveFailed,3,",
        ",Cover,1,1,",
        ",Cover,2,1,",
        ",Cover,3,1,",
    ] {
        assert!(csv.contains(row), "{csv}");
    }
    assert!(!csv.contains("private"));
    assert!(!csv.contains(&format!("{book}")));
}

#[test]
fn broken_history_does_not_block_a_turn_checkpoint_or_cold_resume() {
    let card = card::Card::new();
    let root = &card.0;
    fs::write(root.join("book.epub"), card::EPUB).unwrap();
    let state = root.join("Sinopia");
    fs::create_dir(&state).unwrap();
    fs::create_dir(state.join("x4log0.bin")).unwrap();
    let mut reader = start(root);
    reader.diagnostics.set_enabled(root, true).unwrap();
    assert!(reader.diagnostics.failed());
    for action in [tap(128, 646), tap(120, 180), NEXT] {
        assert!(!input(&mut reader, action));
    }
    let position = reader.app().session().displayed().unwrap();
    assert_eq!(reader.app().session().tools().totals().turns, 1);
    assert!(input(&mut reader, Input::Sleep));
    reader.into_sleep_screen(&Offline);
    let reader = start(root);
    assert_eq!(reader.app().session().displayed(), Some(position));
}

#[test]
fn first_fault_survives_an_abrupt_restart_but_retries_do_not_write_per_poll() {
    let card = card::Card::new();
    let root = &card.0;
    let mut log = Log::open(root);
    log.set_enabled(root, true).unwrap();
    log.record(root, Kind::Touch, [0, 1, 0, 0]);
    let saved = store::load(root).unwrap();
    assert_eq!(saved.last().unwrap().kind, Kind::Touch);
    for _ in 0..5 {
        log.record(root, Kind::Touch, [1, 1, 0, 0]);
        log.record(root, Kind::Touch, [0, 1, 0, 0]);
    }
    assert_eq!(store::load(root).unwrap(), saved);
    log.record(root, Kind::SaveFailed, [Save::Position as u32, 0, 0, 0]);
    log.record(root, Kind::Turn, [12, 8, 1, 0]);
    drop(log);
    let log = Log::open(root);
    assert!(
        log.export(root)
            .unwrap()
            .ends_with(b",SaveFailed,1,0,0,0\n")
    );
}
