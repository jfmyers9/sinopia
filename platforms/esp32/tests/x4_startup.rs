//! Mounted X4 Pro startup with disposable files and a synchronous host panel.
#![cfg(feature = "sdcard")]

#[path = "support/card.rs"]
mod card;

use card::{Card, EPUB, another_epub};
use sinopia_core::{Display, Frame, Input};
use sinopia_esp32::{
    checksum,
    waveshare::Button,
    x4::{
        App, Event, SHELF_LABELS,
        input::{Contact, PageKeys},
    },
};
use sinopia_reader::Limits;
use std::{fs, io};

#[derive(Default)]
struct Panel {
    accepted: usize,
    last: u32,
    reject: bool,
}

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(frame.pixels().len(), 48_000);
        if self.reject {
            return Err(io::Error::other("refresh rejected"));
        }
        self.accepted += 1;
        self.last = checksum(frame);
        Ok(())
    }
}

fn open(card: &Card) -> App<'_> {
    App::open(&card.0, Limits::embedded().frame(480, 800).unwrap()).unwrap()
}

fn step(app: &mut App<'_>, panel: &mut Panel, event: Event) {
    app.step(panel, event, &SHELF_LABELS).unwrap();
    assert_eq!(checksum(app.frame()), panel.last);
}

fn tap(x: u16, y: u16) -> Event {
    let mut contact = Contact::default();
    let [xl, xh] = x.to_le_bytes();
    let [yl, yh] = y.to_le_bytes();
    assert_eq!(
        contact.report(&[0x81, 0, xl, xh, yl, yh, 1, 0, 0], 10),
        None
    );
    contact.report(&[0x80], 100).unwrap()
}

fn press(next: bool, samples: usize) -> Event {
    let mut keys = PageKeys::default();
    let idle = [(true, true); 4];
    let events: Vec<_> = idle
        .into_iter()
        .chain(std::iter::repeat_n((next, !next), samples))
        .chain(idle)
        .filter_map(|(left, right)| keys.sample(left, right))
        .collect();
    assert_eq!(events.len(), 1);
    events[0]
}

fn two_books() -> Card {
    let card = Card::new();
    let books = card.0.join("Books");
    fs::create_dir(&books).unwrap();
    let a = books.join("A.epub");
    fs::write(&a, EPUB).unwrap();
    another_epub(&a, &books.join("B.epub"));
    card
}

#[test]
fn fresh_shelf_to_two_books_and_back_across_cold_boots() {
    let card = two_books();
    let mut panel = Panel::default();
    let mut app = open(&card);
    let pixels = app.frame().pixels().as_ptr();
    app.start(&mut panel).unwrap();
    assert_eq!(panel.accepted, 1);
    assert_eq!(app.session().path(), None);
    assert_eq!(app.session().displayed(), None);
    let shelf = app.session().shelf().unwrap();
    let first = shelf.books()[0].id.unwrap();
    let second = shelf.books()[1].id.unwrap();
    assert_ne!(first, second);
    let next = press(true, 10);
    let select = press(true, 81);
    let back = press(false, 81);
    step(&mut app, &mut panel, back);
    assert_eq!(panel.accepted, 1);
    step(&mut app, &mut panel, next);
    assert_eq!(app.session().shelf().unwrap().focus(), 1);
    step(&mut app, &mut panel, Event::Sleep);
    step(&mut app, &mut panel, Event::Wake);
    assert_eq!(app.session().displayed(), None);
    assert!(!card.0.join("Sinopia").exists());

    // Complete a selection, turn and Aa adjustment using only page contacts.
    step(&mut app, &mut panel, select);
    assert_eq!(app.session().reader().book_id(), second);
    assert!(!app.session().library_open());
    let initial = app.session().displayed().unwrap();
    step(&mut app, &mut panel, next);
    let anchor = app.session().displayed().unwrap();
    assert_ne!(initial, anchor);
    for event in [select, next, select] {
        step(&mut app, &mut panel, event);
    }
    assert_eq!(app.session().screen().size(), 25);
    assert_eq!(app.session().displayed(), Some(anchor));
    let second_page = panel.last;
    step(&mut app, &mut panel, back);
    assert!(app.session().library_open());
    assert_eq!(app.frame().pixels().as_ptr(), pixels);
    drop(app);

    let mut app = open(&card);
    assert_eq!(app.session().displayed(), None);
    app.start(&mut panel).unwrap();
    assert_eq!(app.session().reader().book_id(), second);
    assert_eq!(app.session().screen().size(), 25);
    assert_eq!(app.session().displayed(), Some(anchor));
    assert_eq!(panel.last, second_page);

    // Raw portrait contacts select a different book with its own settings.
    step(&mut app, &mut panel, tap(240, 780));
    step(&mut app, &mut panel, tap(240, 90));
    assert_eq!(app.session().reader().book_id(), first);
    assert_eq!(app.session().screen().size(), 24);
    assert!(app.session().reader().is_first());
    step(&mut app, &mut panel, tap(450, 400));
    step(&mut app, &mut panel, tap(450, 400));
    let saved = app.session().displayed().unwrap();
    let first_page = panel.last;
    drop(app);

    let mut app = open(&card);
    app.start(&mut panel).unwrap();
    assert_eq!(app.session().reader().book_id(), first);
    assert_eq!(app.session().displayed(), Some(saved));
    assert_eq!(panel.last, first_page);
    step(&mut app, &mut panel, back);
    step(&mut app, &mut panel, tap(240, 162));
    assert_eq!(app.session().reader().book_id(), second);
    assert_eq!(panel.last, second_page);
}

#[test]
fn rejected_root_and_book_presentations_do_not_publish_a_selection() {
    let card = two_books();
    let mut panel = Panel {
        reject: true,
        ..Panel::default()
    };
    let mut app = open(&card);
    assert!(app.start(&mut panel).is_err());
    assert!(!app.session().library_open());
    assert_eq!(app.session().displayed(), None);
    drop(app);

    panel.reject = false;
    let mut app = open(&card);
    app.start(&mut panel).unwrap();
    panel.reject = true;
    assert!(app.step(&mut panel, tap(240, 162), &SHELF_LABELS).is_err());
    assert!(app.session().library_open());
    assert_eq!(app.session().path(), None);
    assert_eq!(app.session().displayed(), None);
    panel.reject = false;
    assert!(app.step(&mut panel, tap(240, 90), &SHELF_LABELS).is_err());
    drop(app);
    assert!(!card.0.join("Sinopia").exists());
    assert_eq!(panel.accepted, 1);
}

#[test]
fn missing_identity_returns_to_shelf_and_rename_is_published_only_after_refresh() {
    let card = Card::new();
    let original = card.0.join("old.epub");
    fs::write(&original, EPUB).unwrap();
    let mut app = open(&card);
    let mut panel = Panel::default();
    app.start(&mut panel).unwrap();
    step(&mut app, &mut panel, tap(240, 90));
    step(&mut app, &mut panel, tap(450, 300));
    let id = app.session().reader().book_id();
    let page = panel.last;
    drop(app);

    let removed = card.0.join("removed");
    fs::rename(&original, &removed).unwrap();
    another_epub(&removed, &original);
    let mut app = open(&card);
    app.start(&mut panel).unwrap();
    assert!(app.session().library_open());
    assert_eq!(app.session().displayed(), None);
    drop(app);
    assert_eq!(
        fs::read_to_string(card.0.join("Sinopia/last.id")).unwrap(),
        id.to_string()
    );

    let renamed = card.0.join("new.epub");
    fs::rename(removed, &renamed).unwrap();
    let mut app = open(&card);
    assert_eq!(app.session().path(), Some(renamed.as_path()));
    panel.reject = true;
    assert!(app.start(&mut panel).is_err());
    assert_eq!(app.session().displayed(), None);
    drop(app);
    let hint = card.0.join("Sinopia/last.txt");
    assert_eq!(fs::read_to_string(&hint).unwrap(), "old.epub");
    panel.reject = false;
    let mut app = open(&card);
    app.start(&mut panel).unwrap();
    assert_eq!(panel.last, page);
    assert_eq!(fs::read_to_string(hint).unwrap(), "new.epub");
}

#[test]
fn empty_and_broken_cards_never_fall_through_to_sample_reading() {
    let card = Card::new();
    for count in [0, 6] {
        for number in 0..count {
            fs::write(card.0.join(format!("{number}.epub")), b"broken").unwrap();
        }
        let mut panel = Panel::default();
        let mut app = open(&card);
        app.start(&mut panel).unwrap();
        assert_eq!(app.session().shelf().unwrap().books().len(), count.min(5));
        for _ in 0..5 {
            step(
                &mut app,
                &mut panel,
                Event::Button(Button::Page(Input::Next)),
            );
        }
        if count > 0 {
            assert_eq!(app.session().shelf().unwrap().page_number(), 2);
        }
        step(&mut app, &mut panel, tap(240, 90));
        step(&mut app, &mut panel, Event::Button(Button::HoldMiddle));
        assert!(app.session().library_open());
        assert_eq!(app.session().displayed(), None);
        assert_eq!(app.session().path(), None);
    }
    assert!(!card.0.join("Sinopia").exists());
    // The original diagnostic API retains its bundled sample fallback.
    let diagnostic = card.open(&Limits::embedded().frame(480, 800).unwrap());
    assert!(!diagnostic.library_open());
    assert!(!diagnostic.reader().page_text().is_empty());
}

#[test]
fn rejected_turn_and_book_switch_keep_the_last_acknowledged_page() {
    let card = two_books();
    let mut panel = Panel::default();
    let mut app = open(&card);
    app.start(&mut panel).unwrap();
    step(&mut app, &mut panel, tap(240, 90));
    step(&mut app, &mut panel, tap(450, 300));
    let id = app.session().reader().book_id();
    let anchor = app.session().displayed().unwrap();
    let page = panel.last;
    drop(app);

    for switch in [false, true] {
        let mut app = open(&card);
        app.start(&mut panel).unwrap();
        assert_eq!(panel.last, page);
        let action = if switch {
            step(&mut app, &mut panel, tap(240, 780));
            tap(240, 162)
        } else {
            tap(450, 300)
        };
        panel.reject = true;
        assert!(app.step(&mut panel, action, &SHELF_LABELS).is_err());
        assert_eq!(app.session().displayed(), Some(anchor));
        assert_eq!(app.session().reader().book_id(), id);
        drop(app);
        panel.reject = false;
    }
    let mut app = open(&card);
    app.start(&mut panel).unwrap();
    assert_eq!(app.session().reader().book_id(), id);
    assert_eq!(app.session().displayed(), Some(anchor));
    assert_eq!(panel.last, page);
}

#[test]
fn long_page_contacts_require_release_and_never_steal_a_chord() {
    assert_eq!(press(true, 80), Event::Button(Button::Page(Input::Next)));
    assert_eq!(press(true, 81), Event::Button(Button::Middle));
    assert_eq!(press(false, 300), Event::Button(Button::HoldMiddle));
    let mut keys = PageKeys::default();
    let mut events = Vec::new();
    for (levels, count) in [
        ((true, false), 100), // held at boot
        ((true, true), 4),
        ((true, false), 100), // held before a tools chord
        ((false, false), 90),
        ((false, true), 100),
        ((true, true), 4),
        ((false, true), 10),
        ((true, true), 4),
    ] {
        for _ in 0..count {
            if let Some(event) = keys.sample(levels.0, levels.1) {
                events.push(event);
            }
        }
    }
    assert_eq!(
        events,
        [
            Event::Button(Button::Tools),
            Event::Button(Button::Page(Input::Previous)),
        ]
    );
}

#[test]
fn native_hints_fit_the_portrait_shelf() {
    use sinopia_core::controls::draw_library;

    // Landscape keeps the same font scale and leaves room to detect overflow.
    let mut wide = Limits::embedded().frame(800, 480).unwrap();
    for hint in [
        SHELF_LABELS.browse,
        SHELF_LABELS.actions,
        SHELF_LABELS.empty,
        SHELF_LABELS.scan_error,
        SHELF_LABELS.open_error,
    ] {
        draw_library(&mut wide, sinopia_fonts::SERIF, &[], None, "", hint).unwrap();
        for row in wide.pixels().chunks_exact(wide.stride()).skip(448) {
            assert!(row[(480 - 24) / 8..].iter().all(|&b| b == 255), "{hint}");
        }
    }
}
