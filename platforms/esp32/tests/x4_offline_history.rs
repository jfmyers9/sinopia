//! Mounted X4 reading history across two book identities and fresh App instances.
#![cfg(feature = "sdcard")]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use card::{Card, EPUB, another_epub};
use sinopia_core::{Display, Frame, Input, touch::Gesture::Tap};
use sinopia_device::overview::OverviewScan;
use sinopia_esp32::{
    checksum,
    waveshare::Button::{HoldMiddle, Middle, Page},
    x4::{App, Event, Event::*, SHELF_LABELS},
};
use sinopia_reader::Limits;
use sinopia_storage::record;
use std::{fs, io, thread, time::Duration};

const NEXT: Event = Button(Page(Input::Next));
const SELECT: Event = Button(Middle);
const BACK: Event = Button(HoldMiddle);

#[derive(Default)]
struct Panel {
    visible: u32,
    reject: bool,
}

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(frame.pixels().len(), 48_000);
        if self.reject {
            return Err(io::Error::other("draw rejected"));
        }
        self.visible = checksum(frame);
        Ok(())
    }
}

fn boot<'a>(card: &'a Card, panel: &mut Panel) -> App<'a> {
    let mut app = App::open(&card.0, Limits::embedded().frame(480, 800).unwrap()).unwrap();
    assert!(app.session().displayed().is_none());
    app.start(panel).unwrap();
    app
}

fn step(app: &mut App<'_>, panel: &mut Panel, event: Event) {
    app.step(panel, event, &SHELF_LABELS).unwrap();
    assert_eq!(checksum(app.frame()), panel.visible);
}

fn saved_ms(card: &Card, sessions: u64, turns: u64) -> u64 {
    let mut scan = OverviewScan::open(&card.0.join("Sinopia")).unwrap();
    while !scan.advance(1).unwrap() {}
    assert_eq!(scan.skipped(), 0);
    assert_eq!(scan.overview().books, 2);
    let totals = &scan.overview().totals;
    assert_eq!((totals.sessions, totals.turns), (sessions, turns));
    assert_eq!(totals.undated_ms, totals.active_ms);
    assert_eq!(totals.today_ms, None);
    totals.active_ms
}

#[test]
fn offline_turns_belong_only_to_the_presented_book_and_passage() {
    let card = Card::new();
    let books = card.0.join("Books");
    fs::create_dir(&books).unwrap();
    fs::write(books.join("A.epub"), EPUB).unwrap();
    another_epub(&books.join("A.epub"), &books.join("B.epub"));
    let state = card.0.join("Sinopia");
    let mut panel = Panel::default();
    let mut app = boot(&card, &mut panel);
    let rows = app.session().shelf().unwrap().books();
    let first = rows[0].id.unwrap();
    let second = rows[1].id.unwrap();
    assert_ne!(first, second);
    step(&mut app, &mut panel, NEXT);
    assert!(!state.exists());
    step(&mut app, &mut panel, SELECT);
    assert_eq!(app.session().reader().book_id(), second);

    // Use the actual monotonic clock. Cross a millisecond boundary in each
    // paused interval and compare exact snapshots without a timing ceiling.
    let pause = || thread::sleep(Duration::from_millis(3));
    pause();
    step(&mut app, &mut panel, NEXT);
    step(&mut app, &mut panel, Touch(Tap(450, 400)));
    let passage = app.session().displayed().unwrap();
    let progress = state.join(format!("{second}.position"));
    assert_eq!(
        fs::read_to_string(&progress).unwrap(),
        record::encode(passage)
    );
    step(&mut app, &mut panel, SELECT);
    let hidden = app.session().tools().totals();
    assert_eq!((hidden.sessions, hidden.turns), (1, 2));
    assert!(hidden.active_ms > 0);
    pause();
    step(&mut app, &mut panel, NEXT);
    step(&mut app, &mut panel, SELECT);
    assert_eq!(app.session().screen().size(), 25);
    assert_eq!(app.session().displayed(), Some(passage));
    assert_eq!(app.session().tools().totals(), hidden);
    let reflowed = panel.visible;

    step(&mut app, &mut panel, Sleep);
    let asleep = app.session().tools().totals();
    step(&mut app, &mut panel, NEXT);
    panel.reject = true;
    assert!(app.step(&mut panel, Wake, &SHELF_LABELS).is_err());
    assert!(app.sleeping());
    pause();
    panel.reject = false;
    step(&mut app, &mut panel, Wake);
    assert_eq!(app.session().tools().totals(), asleep);
    assert_eq!(panel.visible, reflowed);

    step(&mut app, &mut panel, BACK);
    assert!(app.session().library_open());
    let shelf = app.session().tools().totals();
    step(&mut app, &mut panel, Sleep);
    step(&mut app, &mut panel, Wake);
    pause();
    step(&mut app, &mut panel, BACK);
    assert_eq!(app.session().tools().totals(), shelf);
    assert_eq!(panel.visible, reflowed);
    step(&mut app, &mut panel, BACK);
    let second_saved = app.session().tools().totals();
    assert_eq!((second_saved.sessions, second_saved.turns), (1, 2));
    step(&mut app, &mut panel, Touch(Tap(240, 90)));
    assert_eq!(app.session().reader().book_id(), first);
    assert_eq!(app.session().tools().totals().sessions, 0);
    step(&mut app, &mut panel, NEXT);
    step(&mut app, &mut panel, BACK);
    let first_saved = app.session().tools().totals();
    assert_eq!((first_saved.sessions, first_saved.turns), (1, 1));
    step(&mut app, &mut panel, Touch(Tap(240, 162)));
    assert_eq!(app.session().reader().book_id(), second);
    assert_eq!(app.session().displayed(), Some(passage));
    assert_eq!(panel.visible, reflowed);
    assert_eq!(app.session().tools().totals(), second_saved);
    assert_eq!(
        saved_ms(&card, 2, 3),
        first_saved.active_ms + second_saved.active_ms
    );

    step(&mut app, &mut panel, Button(Page(Input::Previous)));
    let accepted = app.session().displayed().unwrap();
    let page = panel.visible;
    let checkpoint = app.session().tools().totals();
    assert_eq!((checkpoint.sessions, checkpoint.turns), (2, 3));
    panel.reject = true;
    assert!(app.step(&mut panel, NEXT, &SHELF_LABELS).is_err());
    let rejected = app.session().screen().anchor();
    assert_ne!(accepted, rejected);
    assert_eq!(app.session().displayed(), Some(accepted));
    assert_eq!(app.session().tools().totals(), checkpoint);
    assert_eq!(
        saved_ms(&card, 3, 4),
        first_saved.active_ms + checkpoint.active_ms
    );
    drop(app);

    // Close can credit the tail on the last visible page. Reopening must
    // inherit exactly that settled total, with no extra turn or session.
    let settled = saved_ms(&card, 3, 4);
    assert_eq!(
        fs::read_to_string(progress).unwrap(),
        record::encode(accepted)
    );
    let mut panel = Panel::default();
    let mut app = boot(&card, &mut panel);
    assert_eq!(app.session().reader().book_id(), second);
    assert_eq!(app.session().screen().size(), 25);
    assert_eq!(app.session().displayed(), Some(accepted));
    assert_eq!(panel.visible, page);
    let restored = app.session().tools().totals();
    assert_eq!((restored.sessions, restored.turns), (2, 3));
    assert_eq!(first_saved.active_ms + restored.active_ms, settled);
    step(&mut app, &mut panel, NEXT);
    assert_eq!(app.session().displayed(), Some(rejected));
    let retried = app.session().tools().totals();
    assert_eq!((retried.sessions, retried.turns), (3, 4));
    assert_eq!(
        saved_ms(&card, 4, 5),
        first_saved.active_ms + retried.active_ms
    );
}
