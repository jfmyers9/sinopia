//! Exercise both filesystem adapters, using only isolated temporary roots.
use super::*;
use crate::library::tests::EPUB;
use sinopia_core::{
    Display,
    controls::{Cause, Command::*},
};
use sinopia_esp32::{
    waveshare::Button::{Middle, Page},
    x4::{
        Event,
        daily::{Host, Input as Contact, Reader},
    },
};
use sinopia_kindle::{PW5, filesystem::Library};
use std::{cell::RefCell, fs, rc::Rc};

struct Fixture;
impl Host for Fixture {
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}
impl Display for Fixture {
    type Error = io::Error;
    fn present(&mut self, _: &Frame) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn x4_highlight_reopens_on_paperwhite_and_bookmark_returns_to_desktop() {
    let x4 = tempfile::tempdir().unwrap();
    let desktop = tempfile::tempdir().unwrap();
    let kindle = tempfile::tempdir().unwrap();
    let progress = desktop.path().join("progress");
    let card = x4.path().join("Sinopia");
    let state = kindle.path().join("state");
    fs::write(x4.path().join("clock.epub"), EPUB).unwrap();
    fs::write(kindle.path().join("renamed.epub"), EPUB).unwrap();
    fs::create_dir(&state).unwrap();

    let mut reader = Reader::open(x4.path(), &mut Fixture).unwrap();
    reader.start(&mut Fixture).unwrap();
    let next = Page(Input::Next);
    let prev = Page(Input::Previous);
    for button in [
        Middle, Middle, next, Middle, prev, prev, Middle, next, Middle, Middle, next, Middle,
    ] {
        let input = Contact::Reader(Event::Button(button));
        assert!(!reader.step(&mut Fixture, input, &mut Fixture).unwrap());
    }
    let id = reader.app().session().reader().book_id();
    assert_eq!(reader.app().session().tools().totals().turns, 1);
    reader
        .step(&mut Fixture, Contact::Sleep, &mut Fixture)
        .unwrap();
    drop(reader);
    let review =
        |dir: &Path| Review::open(dir.into(), Some(progress.clone()), None, Some(id)).unwrap();
    assert_eq!(review(&card).copy(true).unwrap(), 1);
    let highlight = Marks::load(&progress, id).unwrap().entries()[0].clone();
    assert!(highlight.end.is_some());
    assert_eq!(review(&state).copy(false).unwrap(), 1);

    let mut paperwhite = Library::open(kindle.path(), &state).unwrap();
    let events = Rc::new(RefCell::new(Vec::new()));
    let trace = events.clone();
    paperwhite.on_event(move |_, anchor, cause| trace.borrow_mut().push((anchor, cause)));
    // Visit the imported highlight, then bookmark that passage.
    let shown = paperwhite
        .run(
            PW5,
            crate::DEFAULT_FONT,
            &sinopia_reader::Limits {
                format: sinopia_core::PixelFormat::Gray8,
                frame_bytes: usize::from(PW5.width) * usize::from(PW5.height),
                ..sinopia_reader::Limits::embedded()
            },
            &mut Fixture,
            [Select, Down, Down, Select, Down, Select],
        )
        .unwrap();
    assert_eq!(shown, Some(highlight.start));
    assert!(events.borrow().contains(&(highlight.start, Cause::Jump)));
    assert!(
        !events
            .borrow()
            .iter()
            .any(|(_, cause)| *cause == Cause::Turn)
    );
    assert_eq!(review(&state).copy(true).unwrap(), 1);
    assert_eq!(review(&card).copy(false).unwrap(), 1);
    let merged = Marks::load(&progress, id).unwrap();
    assert_eq!(merged.entries().len(), 2);
    assert_eq!(merged.entries()[1], highlight);
    assert_eq!(merged.entries(), Marks::load(&card, id).unwrap().entries());
    assert_eq!(merged.entries(), Marks::load(&state, id).unwrap().entries());

    let stats = Statistics::new(Some(desktop.path().join("statistics")));
    let cancel = AtomicBool::new(false);
    for _ in 0..2 {
        assert_eq!(stats.import_device("x4-pro", &card, &cancel).unwrap(), 1);
        assert_eq!(stats.import_device("kindle", &state, &cancel).unwrap(), 1);
    }
    let mut scan = stats.overview().unwrap().unwrap();
    while !scan.advance(1).unwrap() {}
    assert_eq!(scan.overview().books, 1);
    assert_eq!(scan.overview().totals.turns, 1);
    assert_eq!(scan.overview().totals.sessions, 2);
}
