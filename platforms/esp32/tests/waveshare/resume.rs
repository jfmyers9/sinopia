use super::{
    Probe,
    card::{Card, EPUB, another_epub},
};
use sinopia_core::{Display, Frame, Input, ProgressStore, controls::Change};
use sinopia_esp32::{
    checksum,
    sdcard::Session,
    waveshare::{
        Button::{self, HoldMiddle, Middle},
        Buttons, Waveshare, framebuffer, render_screen,
    },
};
use sinopia_storage::FileProgressStore;
use std::{fs, iter::repeat_n, path::Path};

const UP: Button = Button::Page(Input::Previous);
const DOWN: Button = Button::Page(Input::Next);

struct Simulator<'a> {
    session: Session<'a>,
    frame: Frame,
    keys: Buttons,
    bus: Probe,
}

impl<'a> Simulator<'a> {
    fn boot(card: &'a Card) -> Self {
        let mut frame = framebuffer().unwrap();
        let mut session = card.open(&frame);
        let mut bus = Probe::default();
        render_screen(session.screen(), &mut frame).unwrap();
        Waveshare::new(&mut bus).present(&frame).unwrap();
        session.presented();
        let simulator = Self {
            session,
            frame,
            keys: Buttons::for_reader(),
            bus,
        };
        simulator.check_refresh();
        simulator
    }

    fn check_refresh(&self) {
        assert_eq!(
            self.bus
                .commands
                .iter()
                .filter(|(op, _)| *op == 0x20)
                .count(),
            1
        );
        assert!(self.bus.parked);
        for plane in [0x24, 0x26] {
            let (_, pixels) = self
                .bus
                .commands
                .iter()
                .find(|(op, _)| *op == plane)
                .unwrap();
            assert!(
                pixels.as_slice() == self.frame.pixels(),
                "incorrect pixels in plane {plane:#x}"
            );
        }
    }

    fn press(&mut self, expected: Button) -> Change {
        let (levels, samples) = match expected {
            UP => ((true, false, false), 8),
            DOWN => ((false, false, true), 8),
            Middle => ((false, true, false), 8),
            HoldMiddle => ((false, true, false), 100),
            Button::Tools => ((true, false, true), 100),
        };
        let released = (false, false, false);
        let samples = repeat_n(released, 4)
            .chain(repeat_n(levels, samples))
            .chain(repeat_n(released, 4));
        self.bus = Probe::default();
        let mut change = None;
        for (up, middle, down) in samples {
            if let Some(button) = self.keys.sample(up, middle, down) {
                assert_eq!(button, expected);
                assert!(change.is_none(), "duplicate gesture during {expected:?}");
                change = Some(
                    self.session
                        .press(&mut self.frame, &mut Waveshare::new(&mut self.bus), button)
                        .unwrap(),
                );
            }
        }
        let change = change.expect("one debounced gesture");
        if change == Change::None {
            assert!(self.bus.commands.is_empty());
        } else {
            self.check_refresh();
        }
        change
    }

    fn poll(&mut self) -> Change {
        self.bus = Probe::default();
        let change = self
            .session
            .poll_tools(&mut self.frame, &mut Waveshare::new(&mut self.bus))
            .unwrap();
        if change == Change::None {
            assert!(self.bus.commands.is_empty());
        } else {
            self.check_refresh();
        }
        change
    }

    fn select_book(&mut self, path: &Path) {
        // The five-slot shelf follows filesystem order on the simulated card.
        let shelf = self.session.shelf().unwrap();
        let target = shelf
            .books()
            .iter()
            .position(|book| book.locations.iter().any(|location| location == path))
            .unwrap();
        let focus = shelf.focus();
        let direction = if target < focus { UP } else { DOWN };
        for _ in 0..target.abs_diff(focus) {
            assert_eq!(self.press(direction), Change::Redraw);
        }
        assert_eq!(self.press(Middle), Change::Closed);
        assert_eq!(self.session.path(), Some(path));
    }
}

#[test]
fn tools_preserve_the_displayed_passage_and_exclude_modal_time() {
    let card = Card::new();
    fs::write(card.0.join("book.epub"), EPUB).unwrap();
    let mut sim = Simulator::boot(&card);
    let pixels = sim.frame.pixels().as_ptr();
    let id = sim.session.reader().book_id();
    assert_eq!(sim.session.tools().totals().sessions, 0);
    assert_eq!(sim.press(DOWN), Change::Turned);
    assert_eq!(sim.session.tools().totals().sessions, 1);
    let anchor = sim.session.screen().anchor();
    let page = checksum(&sim.frame);
    let record = card.0.join(format!("Sinopia/{id}.position"));
    let saved = fs::read(&record).unwrap();
    assert_eq!(sim.session.tools().totals().turns, 1);

    assert_eq!(sim.press(Button::Tools), Change::Opened);
    let menu = checksum(&sim.frame);
    assert_ne!(menu, page);
    let hidden = sim.session.tools().totals();
    assert_eq!(sim.press(Button::Tools), Change::None);
    assert_eq!(sim.press(Middle), Change::Redraw); // Statistics
    assert_ne!(checksum(&sim.frame), menu);
    assert_eq!(sim.press(HoldMiddle), Change::Closed);
    assert_eq!(sim.session.tools().totals(), hidden);
    assert_eq!(checksum(&sim.frame), page);

    for cancel in [true, false] {
        assert_eq!(sim.press(Button::Tools), Change::Opened);
        assert_eq!(sim.press(DOWN), Change::Redraw);
        assert_eq!(sim.press(UP), Change::Redraw);
        assert_eq!(sim.press(DOWN), Change::Redraw);
        assert_eq!(sim.press(Middle), Change::Redraw); // Dictionary
        assert!(sim.session.tools().loading());
        if !cancel {
            // No files installed. A completed lookup shows setup guidance.
            assert_eq!(sim.poll(), Change::Redraw);
            assert!(!sim.session.tools().loading());
        }
        assert_eq!(sim.press(HoldMiddle), Change::Closed);
        assert!(!sim.session.tools().active());
        assert!(!sim.session.tools().loading());
        assert_eq!(sim.poll(), Change::None);
        assert_eq!(checksum(&sim.frame), page);
    }
    for open in [Middle, HoldMiddle] {
        assert_eq!(sim.press(open), Change::Opened);
        let hidden = sim.session.tools().totals();
        assert_eq!(sim.press(Button::Tools), Change::None);
        assert_eq!(sim.press(HoldMiddle), Change::Closed);
        assert_eq!(sim.session.tools().totals(), hidden);
        assert_eq!(checksum(&sim.frame), page);
    }
    assert_eq!(sim.press(Middle), Change::Opened);
    assert_eq!(sim.press(DOWN), Change::Redraw);
    assert_eq!(sim.press(Middle), Change::Reflow);
    assert_eq!(sim.session.screen().anchor(), anchor);
    assert_eq!(sim.frame.pixels().as_ptr(), pixels);
    assert_eq!(fs::read(&record).unwrap(), saved);
    assert!(!record.with_extension("bak").exists());
    assert_eq!(sim.session.tools().totals().turns, 1);
    assert_eq!(sim.press(DOWN), Change::Turned);
    assert_eq!(sim.session.tools().totals().turns, 2);
}

#[test]
fn resumes_renamed_book_after_waveshare_power_cycle() {
    let card = Card::new();
    let books = card.0.join("Books");
    fs::create_dir(&books).unwrap();
    let original = books.join("original.epub");
    let other = books.join("other.epub");
    fs::write(&original, EPUB).unwrap();
    another_epub(&original, &other);
    let progress = FileProgressStore::on_fat(card.0.join("Sinopia"));

    let mut first = Simulator::boot(&card);
    assert_eq!(first.press(HoldMiddle), Change::Opened);
    first.select_book(&original);
    let book = first.session.reader().book_id();
    assert!(first.session.reader().is_first());
    assert_eq!(first.session.screen().size(), 24);
    for _ in 0..3 {
        assert_eq!(first.press(DOWN), Change::Turned);
    }
    let anchor = first.session.screen().anchor();
    assert_eq!(anchor.chapter, Some(1));
    assert!(anchor.byte_offset > 0);
    assert_eq!(progress.load(book).unwrap(), Some(anchor));

    assert_eq!(first.press(Middle), Change::Opened);
    for _ in 24..28 {
        assert_eq!(first.press(DOWN), Change::Redraw);
    }
    assert_eq!(first.press(Middle), Change::Reflow);
    assert_eq!(first.session.screen().size(), 28);
    assert_eq!(first.session.screen().anchor(), anchor);
    assert_ne!(first.session.reader().position(), anchor);
    // Independent desktop Mono1 export at 28 px, whole-book page 4.
    assert_eq!(checksum(&first.frame), 0x3448_703c);
    let page = first.frame.pixels().to_vec();

    assert_eq!(first.press(HoldMiddle), Change::Opened);
    first.select_book(&other);
    assert_ne!(first.session.reader().book_id(), book);
    assert!(first.session.reader().is_first());
    assert_eq!(first.session.screen().size(), 24);
    assert_eq!(first.press(HoldMiddle), Change::Opened);
    assert_eq!(progress.load(book).unwrap(), Some(anchor));
    drop(first);

    let renamed = books.join("renamed.epub");
    fs::rename(original, &renamed).unwrap();
    let mut rebooted = Simulator::boot(&card);
    assert_eq!(rebooted.session.path(), Some(other.as_path()));
    assert_eq!(rebooted.press(HoldMiddle), Change::Opened);
    rebooted.select_book(&renamed);
    assert_eq!(rebooted.session.reader().book_id(), book);
    assert_eq!(rebooted.session.screen().size(), 28);
    assert_eq!(rebooted.session.screen().anchor(), anchor);
    assert!(rebooted.frame.pixels() == page);
    assert_eq!(progress.load(book).unwrap(), Some(anchor));

    assert_eq!(rebooted.press(DOWN), Change::Turned);
    let next = rebooted.session.screen().anchor();
    assert_ne!(next, anchor);
    assert_eq!(progress.load(book).unwrap(), Some(next));
}
