//! Exercise both filesystem adapters, using only isolated temporary roots.
use super::*;
use crate::library::tests::EPUB;
use crate::progress::statistics::Statistics;
use sinopia_core::{
    Display,
    controls::{Cause, Command::*},
};
use sinopia_device::annotations::Marks;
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
    for button in [
        Middle, Middle, next, // Open the book and turn one page.
        Middle, next, Middle, // Chapter panel → Saved passages.
        next, Middle, Middle, next, Middle, // Select, extend and save the highlight.
    ] {
        let input = Contact::Reader(Event::Button(button));
        assert!(!reader.step(&mut Fixture, input, &mut Fixture).unwrap());
    }
    assert!(reader.reading());
    let id = reader.app().session().reader().book_id();
    assert_eq!(reader.app().session().tools().totals().turns, 1);
    reader
        .step(&mut Fixture, Contact::Sleep, &mut Fixture)
        .unwrap();
    drop(reader);
    let review = |dir: &Path, choice| {
        let key = if dir == card { "x4-pro" } else { "kindle" };
        let baseline = progress.join("reader-exchange-v1").join(key);
        let plan = passages::Plan::preview(&progress, dir, &baseline, id).unwrap();
        plan.apply(choice).unwrap();
    };
    review(&card, passages::Choice::Import);
    let highlight = Marks::load(&progress, id).unwrap().entries()[0].clone();
    assert!(highlight.end.is_some());
    review(&state, passages::Choice::Export);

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
    review(&state, passages::Choice::Import);
    review(&card, passages::Choice::Export);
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

#[test]
fn desktop_to_x4_to_kindle_preserves_the_exact_passage_without_extra_turns() {
    use sinopia_core::{ProgressStore, Publication, ReadingPosition};
    use sinopia_storage::FileProgressStore;
    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("desktop");
    let local = temp.path().join("progress");
    let x4 = temp.path().join("card");
    let card = x4.join("Sinopia");
    let kindle = temp.path().join("kindle");
    let state = kindle.join("state");
    let books = kindle.join("books");
    for dir in [&library, &card, &books, &state] {
        fs::create_dir_all(dir).unwrap();
    }
    let path = library.join("clock.epub");
    fs::write(&path, EPUB).unwrap();
    let id = Publication::open(EPUB).unwrap().book_id();
    let first = ReadingPosition {
        chapter: Some(1),
        byte_offset: 8,
    };
    let mut store = FileProgressStore::new(&local);
    store.save(id, first).unwrap();
    let cancel = AtomicBool::new(false);
    let send = |kind, dir: &Path| {
        let folder = Folder {
            kind,
            device: Profile::inspect(dir).unwrap(),
            library: library.clone(),
            sources: Default::default(),
            stats: None,
            book: Some(Book {
                path: path.clone(),
                id,
                local: local.clone(),
                previous: None,
            }),
        };
        folder.validate().unwrap();
        let books = books::Plan::preview(&library, dir, kind == Kind::Kindle, false, None, &cancel)
            .unwrap();
        assert_eq!(books.apply(&cancel).unwrap().added, 1);
        let plan = position::Plan::preview(&folder, &cancel).unwrap();
        assert_eq!(plan.reader.at, None);
        plan.apply(&folder, false, &cancel).unwrap();
        folder
    };
    let device = send(Kind::X4, &card);
    let mut x = Reader::open(&x4, &mut Fixture).unwrap();
    x.start(&mut Fixture).unwrap();
    for _ in 0..2 {
        x.step(
            &mut Fixture,
            Contact::Reader(Event::Button(Middle)),
            &mut Fixture,
        )
        .unwrap();
    }
    assert_eq!(x.app().session().screen().anchor(), first);
    assert_eq!(x.app().session().tools().totals().turns, 0);
    x.step(
        &mut Fixture,
        Contact::Reader(Event::Button(Page(Input::Next))),
        &mut Fixture,
    )
    .unwrap();
    let next = x.app().session().screen().anchor();
    assert_ne!(next, first);
    assert_eq!(x.app().session().tools().totals().turns, 1);
    x.step(&mut Fixture, Contact::Sleep, &mut Fixture).unwrap();
    drop(x);
    let plan = position::Plan::preview(&device, &cancel).unwrap();
    assert_eq!(plan.reader.at, Some(next));
    assert_eq!(store.load(id).unwrap(), Some(first));
    plan.apply(&device, true, &cancel).unwrap();
    assert_eq!(store.load(id).unwrap(), Some(next));
    send(Kind::Kindle, &state);
    let mut pw = Library::open(&books, &state).unwrap();
    let trace = Rc::new(RefCell::new(Vec::new()));
    let events = trace.clone();
    pw.on_event(move |_, at, cause| events.borrow_mut().push((at, cause)));
    let result = pw
        .run(
            PW5,
            crate::DEFAULT_FONT,
            &sinopia_reader::Limits {
                format: sinopia_core::PixelFormat::Gray8,
                frame_bytes: usize::from(PW5.width) * usize::from(PW5.height),
                ..sinopia_reader::Limits::embedded()
            },
            &mut Fixture,
            [Select],
        )
        .unwrap();
    assert_eq!(result, Some(next));
    assert_eq!(
        &*trace.borrow(),
        &[(next, Cause::Open), (next, Cause::Close)]
    );
}
