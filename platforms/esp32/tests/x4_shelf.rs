//! Touch targets and five-file paging on the daily portrait shelf.
#![cfg(feature = "sdcard")]
#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use card::{Card, EPUB, rewrite_epub};
use sinopia_core::{
    Display, Frame, Input,
    controls::{Change, PortraitLibrary, PortraitRow},
    touch::{
        Gesture::{self, Hold, Tap},
        ShelfTarget, portrait_shelf,
    },
};
use sinopia_esp32::{
    sdcard::{Session, ShelfLabels},
    waveshare::Button,
    x4::{Event, UI_FONT, input::PageKeys},
};
use sinopia_reader::Limits;
use sinopia_storage::library::marks;
use std::{fs, io};

const DAILY: ShelfLabels = ShelfLabels {
    daily: true,
    browse: ShelfLabels::DAILY_BROWSE,
    actions: "Tap an action or go back",
    empty: "Add EPUBs to Books and restart",
    scan_error: "Check the card and restart",
    open_error: "Cannot open this book. Try another.",
};

#[derive(Default)]
struct Panel(usize);

impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, _: &Frame) -> io::Result<()> {
        self.0 += 1;
        Ok(())
    }
}

fn ink(frame: &Frame, left: usize, top: usize, w: usize, h: usize) -> usize {
    (top..top + h)
        .map(|y| {
            (left..left + w)
                .filter(|&x| frame.gray_at(x, y) == 0)
                .count()
        })
        .sum()
}

#[test]
fn portrait_text_uses_the_last_slot_without_changing_the_buffer() {
    let mut frame = Limits::embedded().frame(480, 800).unwrap();
    let buffer = frame.pixels().as_ptr();
    let rows = [
        PortraitRow {
            title: "The Tide Clock",
            author: "Sinopia",
            filename: "the-tide-clock.epub",
            status: "Reading",
        },
        PortraitRow {
            title: "An Inland Voyage",
            author: "Robert Louis Stevenson",
            filename: "inland-voyage.epub",
            status: "Favourite",
        },
        PortraitRow {
            title: "A Journey to the Centre of the Earth",
            author: "Jules Verne",
            filename: "a-journey-to-the-centre-of-the-earth.epub",
            status: "Resume",
        },
        PortraitRow {
            title: "Northanger Abbey",
            author: "Jane Austen",
            filename: "austen-1817.epub",
            status: "",
        },
        PortraitRow {
            title: "The Wind in the Willows",
            author: "Kenneth Grahame",
            filename: "wind-in-the-willows.epub",
            status: "Finished",
        },
    ];
    PortraitLibrary {
        folder: "1/3",
        page: "Page 2",
        hint: DAILY.open_error,
        previous: true,
        next: true,
    }
    .draw(&mut frame, UI_FONT, &rows, Some(0))
    .unwrap();
    assert_eq!(frame.pixels().as_ptr(), buffer);
    assert!(ink(&frame, 0, 0, 112, 64) > 50);
    assert!(ink(&frame, 16, 692, 448, 36) > 50);
    for i in 1..5 {
        let top = 68 + 124 * i;
        for (y, h) in [(22, 38), (68, 34)] {
            assert!(ink(&frame, 28, top + y, 424, h) > 50);
        }
    }
    for x in [12, 332] {
        assert!(ink(&frame, x + 4, 740, 128, 48) > 50);
    }
}

#[test]
fn targets_are_disjoint_and_bounded() {
    use ShelfTarget::{Home, Page, Row};
    assert_eq!(portrait_shelf(0, 0), Some(Home));
    assert_eq!(portrait_shelf(111, 63), Some(Home));
    assert_eq!(portrait_shelf(112, 63), None);
    assert_eq!(portrait_shelf(12, 64), None);
    for i in 0..5 {
        let y = 68 + 124 * i;
        assert_eq!(portrait_shelf(12, y), Some(Row(i as usize)));
        assert_eq!(portrait_shelf(467, y + 123), Some(Row(i as usize)));
        assert_eq!(portrait_shelf(11, y), None);
        assert_eq!(portrait_shelf(468, y), None);
    }
    assert_eq!(portrait_shelf(12, 732), Some(Page(Input::Previous)));
    assert_eq!(portrait_shelf(467, 795), Some(Page(Input::Next)));
    for (x, y) in [
        (40, 688),
        (40, 731),
        (148, 765),
        (331, 764),
        (467, 796),
        (480, 760),
        (0, 800),
    ] {
        assert_eq!(portrait_shelf(x, y), None);
    }
}

#[test]
fn daily_footer_pages_once_and_actions_capture_the_whole_screen() {
    let card = Card::new();
    let books = card.0.join("Books");
    fs::create_dir(&books).unwrap();
    let first = books.join("0.epub");
    fs::write(&first, EPUB).unwrap();
    for i in 1..6 {
        rewrite_epub(
            &first,
            &books.join(format!("{i}.epub")),
            "The Tide Clock",
            &format!("Book {i}"),
        );
    }
    let mut frame = Limits::embedded().frame(480, 800).unwrap();
    let mut session = Session::open_book(&card.0, &first, &frame).unwrap();
    let mut panel = Panel::default();
    let touch = |s: &mut Session<'_>, frame: &mut Frame, panel: &mut Panel, g: Gesture| {
        s.touch(frame, panel, g, &DAILY).unwrap()
    };
    touch(&mut session, &mut frame, &mut panel, Tap(240, 780));
    // Ensure the first window regardless of native filesystem order.
    touch(&mut session, &mut frame, &mut panel, Tap(80, 764));
    assert_eq!(session.shelf().unwrap().books().len(), 5);
    let before = panel.0;
    for g in [
        Tap(50, 30),
        Hold(60, 35),
        Tap(80, 764),
        Tap(240, 764),
        Hold(240, 764),
        Hold(400, 764),
        Tap(80, 710),
    ] {
        assert_eq!(touch(&mut session, &mut frame, &mut panel, g), Change::None);
    }
    assert_eq!(panel.0, before);
    touch(&mut session, &mut frame, &mut panel, Hold(120, 640));
    assert!(session.shelf_actions_open());
    assert_eq!(session.shelf().unwrap().focus(), 4);
    assert_eq!(ink(&frame, 0, 0, 112, 64), 0);
    let actions = frame.pixels().to_vec();
    // The old nine-row Back target is now outside the six visible actions.
    for g in [Tap(50, 30), Tap(400, 764), Tap(240, 592)] {
        assert_eq!(touch(&mut session, &mut frame, &mut panel, g), Change::None);
    }
    assert!(session.shelf_actions_open());
    touch(&mut session, &mut frame, &mut panel, Tap(240, 544));
    assert!(!session.shelf_actions_open());
    assert_eq!(session.shelf().unwrap().focus(), 4);
    // Both active-low contacts held for 900 ms and released together.
    let mut keys = PageKeys::default();
    let events: Vec<_> = (0..98)
        .filter_map(|tick| {
            let released = !(4..94).contains(&tick);
            keys.sample(released, released)
        })
        .collect();
    assert_eq!(events, [Event::Button(Button::Tools)]);
    for key in [Button::Tools, Button::Middle] {
        session
            .press_with_shelf_labels(&mut frame, &mut panel, key, &DAILY)
            .unwrap();
        if key == Button::Tools {
            assert_eq!(frame.pixels(), actions);
        }
    }
    assert!(!session.shelf_actions_open());
    let shelf = session.shelf().unwrap();
    assert_eq!(shelf.focus(), 4);
    for (index, book) in shelf.books().iter().enumerate() {
        let flags = marks::load(&card.0.join("Sinopia"), book.id.unwrap()).unwrap();
        assert_eq!(flags.favourite, index == 4);
    }
    // Refresh from Home must retain the browsing focus independently of
    // the active file, even when they are in different windows.
    let focused = shelf.selected().unwrap().id;
    assert!(session.refresh_shelf(&mut frame, &DAILY).unwrap());
    assert_eq!(session.shelf().unwrap().selected().unwrap().id, focused);
    let before = panel.0;
    touch(&mut session, &mut frame, &mut panel, Tap(400, 764));
    assert_eq!(panel.0, before + 1);
    let shelf = session.shelf().unwrap();
    assert_eq!(
        (shelf.page_number(), shelf.books().len(), shelf.focus()),
        (2, 1, 0)
    );
    assert_eq!(ink(&frame, 332, 732, 136, 64), 0);
    assert_eq!(
        touch(&mut session, &mut frame, &mut panel, Tap(200, 625)),
        Change::None
    );
    assert_eq!(
        touch(&mut session, &mut frame, &mut panel, Tap(400, 764)),
        Change::None
    );
    touch(&mut session, &mut frame, &mut panel, Tap(80, 764));
    assert_eq!(session.shelf().unwrap().page_number(), 1);
    let fifth = session.shelf().unwrap().books()[4].id.unwrap();
    touch(&mut session, &mut frame, &mut panel, Tap(240, 625));
    assert!(!session.library_open());
    assert_eq!(session.reader().book_id(), fifth);
    assert!(!card.0.join("Sinopia/recent.ids").exists());
}

#[test]
fn landscape_and_standard_portrait_still_open_the_compact_second_row() {
    let card = Card::new();
    let books = card.0.join("Books");
    fs::create_dir(&books).unwrap();
    let first = books.join("a.epub");
    fs::write(&first, EPUB).unwrap();
    card::another_epub(&first, &books.join("b.epub"));
    for (w, h, labels) in [
        (800, 480, &DAILY),
        (480, 800, &sinopia_esp32::x4::SHELF_LABELS),
    ] {
        let mut frame = Limits::embedded().frame(w, h).unwrap();
        let mut session = Session::open_book(&card.0, &first, &frame).unwrap();
        let mut panel = Panel::default();
        session
            .touch(&mut frame, &mut panel, Tap(w / 2, h - 10), labels)
            .unwrap();
        let second = session.shelf().unwrap().books()[1].id.unwrap();
        session
            .touch(&mut frame, &mut panel, Tap(w / 2, 162), labels)
            .unwrap();
        assert!(!session.library_open());
        assert_eq!(session.reader().book_id(), second);
    }
}
