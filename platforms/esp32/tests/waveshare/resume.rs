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
use std::{
    collections::BTreeMap,
    fs,
    iter::repeat_n,
    path::{Path, PathBuf},
};

#[path = "dictionary.rs"]
mod dictionary;
#[path = "overview.rs"]
mod overview;
#[path = "sync.rs"]
mod sync;
#[path = "tailnet.rs"]
mod tailnet;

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

    // Every action is local to the library, including Select and Back.
    fn shelf_key(&mut self, key: Button) {
        let totals = self.session.tools().totals();
        let anchor = self.session.screen().anchor();
        let selected = self.session.shelf().unwrap().selected().unwrap().id;
        assert_eq!(self.press(key), Change::Redraw);
        assert_eq!(
            self.session.shelf().unwrap().selected().unwrap().id,
            selected
        );
        assert!(!self.session.tools().active());
        assert_eq!(self.session.tools().totals(), totals);
        assert_eq!(self.session.screen().anchor(), anchor);
    }

    fn shelf_action(&mut self, index: usize) -> u32 {
        self.shelf_key(Button::Tools);
        for _ in 0..index {
            self.shelf_key(DOWN);
        }
        let menu = checksum(&self.frame);
        self.shelf_key(Middle);
        let panel = checksum(&self.frame);
        assert_ne!(panel, menu);
        panel
    }

    fn focus_book(&mut self, path: &Path) {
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
        assert_eq!(self.session.shelf().unwrap().focus(), target);
    }

    fn select_book(&mut self, path: &Path) {
        self.focus_book(path);
        assert_eq!(self.press(Middle), Change::Closed);
        assert_eq!(self.session.path(), Some(path));
    }
}

// Include rotated files, last-book hints, positions and statistics. Only
// the test host takes these snapshots, never the firmware.
fn saves(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    [root.to_owned(), root.join("statistics")]
        .into_iter()
        .flat_map(|dir| fs::read_dir(dir).unwrap())
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .map(|path| {
            let bytes = fs::read(&path).unwrap();
            (path, bytes)
        })
        .collect()
}

#[test]
fn shelf_actions_survive_restart_without_opening_the_highlighted_book() {
    use Button::Tools;
    use sinopia_storage::library::marks::{self, Marks};

    let card = Card::new();
    let state = card.0.join("Sinopia");
    let current = card.0.join("current.epub");
    let other = card.0.join("other.epub");
    fs::write(&current, EPUB).unwrap();
    let mut sim = Simulator::boot(&card);
    another_epub(&current, &other);
    let pixels = sim.frame.pixels().as_ptr();
    let book = sim.session.reader().book_id();
    for key in [DOWN, Middle, DOWN, Middle] {
        sim.press(key);
    }
    let page = checksum(&sim.frame);
    let anchor = sim.session.screen().anchor();
    let settings = sim.session.screen().settings();
    let record = state.join(format!("{book}.position"));
    let saved = fs::read(&record).unwrap();
    assert_eq!(sim.press(HoldMiddle), Change::Opened);
    sim.focus_book(&other);
    let selected = sim.session.shelf().unwrap().selected().unwrap().id.unwrap();
    assert_ne!(selected, book);
    let hidden = sim.session.tools().totals();
    let plain = checksum(&sim.frame);
    assert_eq!(sim.press(Tools), Change::Redraw);
    assert_ne!(checksum(&sim.frame), plain);
    assert_eq!(sim.press(UP), Change::None);
    for key in [DOWN, UP, Middle] {
        assert_eq!(sim.press(key), Change::Redraw);
    }
    let favourite = checksum(&sim.frame);
    assert_ne!(favourite, plain);
    assert_eq!(
        marks::load(&state, selected).unwrap(),
        Marks {
            favourite: true,
            finished: false
        }
    );
    for key in [Tools, DOWN, Middle] {
        assert_eq!(sim.press(key), Change::Redraw);
    }
    let both = checksum(&sim.frame);
    assert_ne!(both, favourite);
    assert_eq!(
        marks::load(&state, selected).unwrap(),
        Marks {
            favourite: true,
            finished: true
        }
    );

    // Statistics and both dismissal gestures are local to the shelf.
    for key in [Tools, DOWN, DOWN, Middle, HoldMiddle, Tools, Tools] {
        assert_eq!(sim.press(key), Change::Redraw);
        assert!(sim.session.library_open());
        assert!(!sim.session.tools().active());
        assert_eq!(
            sim.session.shelf().unwrap().selected().unwrap().id,
            Some(selected)
        );
        assert_eq!(sim.session.tools().totals(), hidden);
    }
    assert_eq!(checksum(&sim.frame), both);
    assert_eq!(sim.press(HoldMiddle), Change::Closed);
    assert_eq!(checksum(&sim.frame), page);
    assert_eq!(sim.frame.pixels().as_ptr(), pixels);
    assert_eq!(sim.session.screen().anchor(), anchor);
    assert_eq!(sim.session.tools().totals().turns, 1);
    assert_eq!(fs::read(&record).unwrap(), saved);
    assert!(!record.with_extension("bak").exists());
    assert!(!state.join(format!("{selected}.position")).exists());
    assert_eq!(marks::load(&state, book).unwrap(), Marks::default());
    assert_eq!(
        fs::read_to_string(state.join("last.txt")).unwrap(),
        "current.epub"
    );
    drop(sim);

    let mut sim = Simulator::boot(&card);
    assert_eq!(sim.session.path(), Some(current.as_path()));
    assert_eq!(sim.session.screen().anchor(), anchor);
    assert_eq!(sim.session.screen().settings(), settings);
    assert_eq!(sim.press(HoldMiddle), Change::Opened);
    sim.focus_book(&other);
    assert_eq!(checksum(&sim.frame), both);
    for key in [Tools, Middle] {
        assert_eq!(sim.press(key), Change::Redraw);
    }
    assert_eq!(
        marks::load(&state, selected).unwrap(),
        Marks {
            favourite: false,
            finished: true
        }
    );
    for key in [Tools, DOWN, Middle] {
        assert_eq!(sim.press(key), Change::Redraw);
    }
    assert_eq!(marks::load(&state, selected).unwrap(), Marks::default());
    assert_eq!(checksum(&sim.frame), plain);
    assert_eq!(sim.press(HoldMiddle), Change::Closed);
    assert_eq!(checksum(&sim.frame), page);
}

#[test]
fn aa_cycles_four_fields_and_reflows_without_advancing_the_passage() {
    use Button::Tools;
    use sinopia_core::{TextStyle, controls::TypeSettings};

    let card = Card::new();
    fs::write(card.0.join("book.epub"), EPUB).unwrap();
    let mut sim = Simulator::boot(&card);
    let pixels = sim.frame.pixels().as_ptr();
    let id = sim.session.reader().book_id();
    let size = card.0.join(format!("Sinopia/sizes/{id}.txt"));
    let position = card.0.join(format!("Sinopia/{id}.position"));
    assert_eq!(sim.press(DOWN), Change::Turned);
    let anchor = sim.session.screen().anchor();
    let saved = fs::read(&position).unwrap();
    let serif = checksum(&sim.frame);
    let initial = sim.session.screen().settings();
    assert_eq!(
        initial,
        TypeSettings {
            font: 0,
            style: TextStyle::new(24)
        }
    );

    assert_eq!(sim.press(Middle), Change::Opened);
    let first_row = checksum(&sim.frame);
    for row in [1, 2, 3, 0] {
        assert_eq!(sim.press(Tools), Change::Redraw);
        assert_eq!(sim.session.screen().menu_draft(), Some((initial, row)));
        assert_eq!(checksum(&sim.frame) == first_row, row == 0);
        assert!(!sim.session.tools().active());
    }
    assert_eq!(sim.press(Middle), Change::Closed);
    assert_eq!(checksum(&sim.frame), serif);
    assert!(!size.exists());

    // Only the face changes. A repeated chord cannot leak into reading tools.
    assert_eq!(sim.press(Middle), Change::Opened);
    assert_eq!(sim.press(Tools), Change::Redraw);
    assert_eq!(sim.press(DOWN), Change::Redraw);
    let sans = TypeSettings { font: 1, ..initial };
    assert_eq!(sim.session.screen().menu_draft(), Some((sans, 1)));
    assert_eq!(sim.session.screen().settings(), initial);
    assert!(!size.exists());
    assert_eq!(sim.press(Middle), Change::Reflow);
    assert_eq!(sim.session.screen().settings(), sans);
    let changed = checksum(&sim.frame);
    assert_ne!(changed, serif);
    assert_eq!(fs::read_to_string(&size).unwrap(), "24");

    for key in [Middle, Tools, UP, Tools, DOWN, Tools, DOWN] {
        sim.press(key);
    }
    assert_eq!(sim.press(HoldMiddle), Change::Closed);
    assert_eq!(sim.session.screen().settings(), sans);
    assert_eq!(checksum(&sim.frame), changed);
    assert!(!size.with_extension("bak").exists());

    assert_eq!(sim.press(Middle), Change::Opened);
    // Custom margins and gap survive resizing after cycling back to size.
    for key in [Tools, Tools, DOWN, DOWN, Tools, DOWN, Tools, DOWN] {
        assert_eq!(sim.press(key), Change::Redraw);
    }
    let custom = TypeSettings {
        font: 1,
        style: TextStyle {
            font_size: 25,
            margin: 32,
            line_gap: 7,
        },
    };
    assert_eq!(sim.session.screen().menu_draft(), Some((custom, 0)));
    assert_eq!(sim.press(Middle), Change::Reflow);
    assert_eq!(sim.session.screen().settings(), custom);
    assert_eq!(fs::read_to_string(&size).unwrap(), "25");
    assert_ne!(checksum(&sim.frame), changed);
    assert_eq!(sim.session.screen().anchor(), anchor);
    assert_eq!(sim.session.tools().totals().turns, 1);
    assert_eq!(fs::read(position).unwrap(), saved);
    assert_eq!(sim.frame.pixels().as_ptr(), pixels);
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
        assert_eq!(sim.press(Button::Tools), Change::Redraw);
        if open == HoldMiddle {
            assert_eq!(sim.press(HoldMiddle), Change::Redraw);
            assert!(sim.session.library_open());
        }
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
