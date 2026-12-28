//! Exercise the configured display and card transactions, with no serial
//! port or live services. The two hosts read the same EPUB and note.
#![cfg(all(feature = "sdcard", not(target_os = "espidf")))]
#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use card::Card;
use sinopia_core::{
    Display, Frame, Input as Turn, Publication, ReadingPosition, TextReader, touch::Gesture,
};
use sinopia_esp32::{
    checksum,
    waveshare::{
        self,
        Button::{self, HoldMiddle, Middle, Page, Tools},
    },
    x4::{
        Event,
        daily::{Host, Input, Reader},
    },
};
use sinopia_storage::record;
use std::{fs, io, path::PathBuf};

const BOOK: &[u8] = include_bytes!("../../../examples/northern-reach.epub");
const SELECT: Input = Input::Reader(Event::Button(Middle));
const BACK: Input = Input::Reader(Event::Button(HoldMiddle));
const PREV: Input = Input::Reader(Event::Button(Page(Turn::Previous)));
const LINKS: Input = Input::Reader(Event::Button(Tools));

fn tap(x: u16, y: u16) -> Input {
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
    bottom: u32,
    reject: bool,
}

impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        if std::mem::take(&mut self.reject) {
            return Err(io::Error::other("rejected"));
        }
        self.crc = checksum(frame);
        self.bottom = crc32fast::hash(&frame.pixels()[(frame.height() - 145) * frame.stride()..]);
        Ok(())
    }
}

fn fixture() -> (Card, PathBuf, ReadingPosition) {
    let card = Card::new();
    fs::write(card.0.join("coast.epub"), BOOK).unwrap();
    let book = Publication::open(BOOK).unwrap();
    let state = card.0.join("Sinopia");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("x4zones.txt"), b"v1 reversed\n").unwrap();
    let save = state.join(format!("{}.position", book.book_id()));
    (card, save, book.fragment_position(1, "tide").unwrap())
}

fn run(reader: &mut Reader<'_>, panel: &mut Panel, inputs: &[Input]) {
    for &input in inputs {
        assert!(!reader.step(panel, input, &mut Offline).unwrap());
    }
}

fn open<'a>(card: &'a Card, panel: &mut Panel) -> Reader<'a> {
    // At 28 px the justified "tide table" link overlaps a page-turn zone.
    fs::write(card.0.join("Sinopia/size.txt"), "28").unwrap();
    let mut r = Reader::open(&card.0, &mut Offline).unwrap();
    r.start(panel).unwrap();
    run(&mut r, panel, &[SELECT, SELECT]);
    assert!(r.reading());
    r
}

// Use the edge third to catch a remapped tap or accidental waveform change.
fn marker(text: &TextReader<'_>) -> Input {
    let start = text.page_text().find("tide table").unwrap();
    let bytes = start..start + "tide table".len();
    for y in (0..752).step_by(6) {
        for x in (0..160).chain(320..480).step_by(4) {
            if text.page_byte_at(x, y).is_some_and(|i| bytes.contains(&i)) {
                return tap(x, y);
            }
        }
    }
    panic!("Expected marker in the edge third")
}

#[test]
fn edge_note_is_not_a_turn_and_dismisses_without_saving_even_after_nested_navigation() {
    let (card, save, _) = fixture();
    let mut panel = Panel::default();
    let mut r = open(&card, &mut panel);
    let session = r.app().session();
    let start = session.displayed();
    let turns = session.tools().totals().turns;
    let page = panel.crc;
    let old = fs::read(&save).ok();
    let hit = marker(session.reader());
    assert!(!r.is_page_turn(hit));
    run(&mut r, &mut panel, &[hit]);
    let preview = panel.crc;
    assert_ne!(preview, page);
    assert!(!r.reading());
    assert!(r.app().sleeping());
    let paused = r.app().session().tools().totals();
    run(&mut r, &mut panel, &[LINKS]);
    let nested = panel.crc;
    assert_ne!(nested, preview);
    run(&mut r, &mut panel, &[SELECT]);
    assert_ne!(panel.crc, nested);
    run(&mut r, &mut panel, &[BACK, BACK]);
    assert_eq!(panel.crc, preview);
    assert_eq!(paused, r.app().session().tools().totals());
    run(&mut r, &mut panel, &[tap(45, 30)]);
    assert!(r.reading());
    assert_eq!(panel.crc, page);
    assert_eq!(r.app().session().displayed(), start);
    assert_eq!(r.app().session().tools().totals().turns, turns);
    assert_eq!(old, fs::read(&save).ok());
}

#[test]
fn button_list_and_direct_tap_open_identical_notes_and_jump_back_saves_only_after_acceptance() {
    let (card, save, note) = fixture();
    let mut panel = Panel::default();
    let mut r = open(&card, &mut panel);
    let start = r.app().session().displayed().unwrap();
    let page = panel.crc;
    let hit = marker(r.app().session().reader());
    run(&mut r, &mut panel, &[hit]);
    // Direct preview says Close, list preview says Back. Their note and footer agree.
    let preview = panel.bottom;
    run(&mut r, &mut panel, &[BACK, SELECT, PREV, SELECT, SELECT]);
    assert_eq!(panel.bottom, preview);
    run(&mut r, &mut panel, &[SELECT]);
    assert!(r.reading());
    assert_eq!(r.app().session().displayed(), Some(note));
    assert_eq!(fs::read_to_string(&save).unwrap(), record::encode(note));
    run(&mut r, &mut panel, &[SELECT, PREV]);
    panel.reject = true;
    run(&mut r, &mut panel, &[SELECT]);
    assert!(!r.reading());
    assert_eq!(r.app().session().displayed(), Some(note));
    assert_eq!(fs::read_to_string(&save).unwrap(), record::encode(note));
    run(&mut r, &mut panel, &[BACK, SELECT, tap(373, 250)]);
    assert!(r.reading());
    assert_eq!(panel.crc, page);
    assert_eq!(r.app().session().displayed(), Some(start));
    assert_eq!(fs::read_to_string(&save).unwrap(), record::encode(start));
    assert_eq!(r.app().session().tools().totals().turns, 0);
}

#[test]
fn a_rejected_preview_never_arms_an_unseen_jump_and_sleep_retains_the_original_book() {
    let (card, save, _) = fixture();
    let mut panel = Panel::default();
    let mut r = open(&card, &mut panel);
    let start = r.app().session().displayed().unwrap();
    let page = panel.crc;
    let hit = marker(r.app().session().reader());
    let before = fs::read(&save).ok();
    panel.reject = true;
    assert!(r.step(&mut panel, hit, &mut Offline).is_err());
    assert!(r.reading());
    assert_eq!(panel.crc, page);
    assert_eq!(fs::read(&save).ok(), before);
    run(&mut r, &mut panel, &[hit]);
    assert!(r.step(&mut panel, Input::Sleep, &mut Offline).unwrap());
    drop(r);
    let mut r = Reader::open(&card.0, &mut Offline).unwrap();
    r.start(&mut panel).unwrap();
    assert_eq!(panel.crc, page);
    assert!(r.reading());
    assert_eq!(r.app().session().displayed(), Some(start));
    assert_eq!(r.app().session().tools().totals().turns, 0);
}

#[test]
fn waveshare_tools_preview_and_return_share_a_single_frame() {
    let (card, save, note) = fixture();
    let mut frame = waveshare::framebuffer().unwrap();
    let ptr = frame.pixels().as_ptr();
    let mut session = card.open(&frame);
    let mut panel = Panel::default();
    session.presented();
    let start = session.displayed().unwrap();
    let down = Page(Turn::Next);
    let mut press = |inputs: &[Button]| {
        for &input in inputs {
            session.press(&mut frame, &mut panel, input).unwrap();
        }
        assert_eq!(frame.pixels().as_ptr(), ptr);
        assert_eq!(session.tools().totals().turns, 0);
        session.displayed().unwrap()
    };
    let old = fs::read(&save).ok();
    assert_eq!(press(&[Tools, down, down, Middle, Middle]), start);
    assert_eq!(old, fs::read(&save).ok());
    assert_eq!(press(&[Middle]), note);
    assert_eq!(fs::read_to_string(&save).unwrap(), record::encode(note));
    assert_eq!(press(&[Tools, down, down, down, Middle]), start);
    assert_eq!(fs::read_to_string(&save).unwrap(), record::encode(start));
}

#[test]
fn repeated_nested_previews_release_the_overlay_and_scan_buffers() {
    let (card, _, _) = fixture();
    let mut panel = Panel::default();
    let mut reader = open(&card, &mut panel);
    let page = panel.crc;
    let hit = marker(reader.app().session().reader());
    // Count only this thread's Rust allocations after warming the card.
    // Excludes allocator overhead, stack, the open reader and driver memory.
    let mut cycle = || {
        assert!(!reader.is_page_turn(hit));
        run(
            &mut reader,
            &mut panel,
            &[hit, LINKS, SELECT, BACK, BACK, BACK],
        );
        assert_eq!(panel.crc, page);
    };
    cycle();
    let usage = allocation_counter::measure(|| {
        for _ in 0..5 {
            cycle();
        }
    });
    eprintln!("nested preview heap {usage:?}");
    assert_eq!((usage.bytes_current, usage.count_current), (0, 0));
    assert!(usage.bytes_max < 512 * 1024);
}

#[test]
fn long_notes_page_with_touch_or_side_keys_without_turning_the_book() {
    let (card, _, _) = fixture();
    // Synthesize a long first paragraph and a distinct second page.
    let path = card.0.join("coast.epub");
    let tmp = card.0.join("long.zip");
    let mut body = String::new();
    for i in 1..120 {
        body.push_str(&format!(
            "Observation {i}. The tide rose as the sun faded. "
        ));
    }
    card::rewrite_epub(&path, &tmp, "High water was marked in blue ink.", &body);
    fs::rename(tmp, path).unwrap();
    let mut panel = Panel::default();
    let mut r = open(&card, &mut panel);
    let page = panel.crc;
    let before = r.app().session().displayed();
    let hit = marker(r.app().session().reader());
    run(&mut r, &mut panel, &[hit]);
    let first = panel.crc;
    let next = Input::Reader(Event::Button(Page(Turn::Next)));
    assert!(!r.is_page_turn(next));
    run(&mut r, &mut panel, &[next]);
    let second = panel.crc;
    assert_ne!(second, first);
    run(&mut r, &mut panel, &[tap(69, 778)]);
    assert_eq!(panel.crc, first);
    run(&mut r, &mut panel, &[tap(400, 778)]);
    assert_eq!(panel.crc, second);
    run(&mut r, &mut panel, &[PREV, BACK]);
    assert_eq!(panel.crc, page);
    assert_eq!(r.app().session().displayed(), before);
    assert_eq!(r.app().session().tools().totals().turns, 0);
}
