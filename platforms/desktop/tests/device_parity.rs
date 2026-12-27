//! Exercise both real filesystem adapters at the same geometry and type size.
use sinopia_core::{
    Display, Frame, Input, TextReader,
    controls::{Cause, Command::*},
    dictionary::DictionaryOverlay,
};
use sinopia_device::Tools;
use sinopia_esp32::{
    checksum,
    sdcard::Session,
    waveshare::{
        Button::{self, HoldMiddle, Middle},
        framebuffer, render_screen,
    },
};
use sinopia_kindle::{Profile, filesystem::Library};
use sinopia_reader::Limits;
use std::{convert::Infallible, fs, path::Path};
use tempfile::TempDir;

const FONT: &[u8] = sinopia_fonts::SERIF;
const PROFILE: Profile = Profile {
    width: 800,
    height: 480,
    font_size: 24,
};
const DEFINITION: &str = "A definition from the local dictionary.";

#[derive(Default)]
struct Panel(Vec<u32>);

impl Display for Panel {
    type Error = Infallible;
    fn present(&mut self, frame: &Frame) -> Result<(), Infallible> {
        assert_eq!(frame.pixels().len(), 48_000);
        self.0.push(checksum(frame));
        Ok(())
    }
}

fn fixture() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("Books")).unwrap();
    fs::write(
        dir.path().join("Books/book.epub"),
        include_bytes!("../../../examples/the-tide-clock.epub"),
    )
    .unwrap();
    dir
}

// Repeated headwords exercise the maximum sparse index without requiring
// a language-specific word list. Generate the files outside heap measurements.
fn dictionary(state: &Path, stem: &str, reader: &TextReader<'_>, count: usize, body: &str) -> u32 {
    let mut overlay = DictionaryOverlay::default();
    overlay.open(reader);
    let mut record = overlay.selected_word(reader).unwrap().as_bytes().to_vec();
    record.push(0);
    record.extend(0u32.to_be_bytes());
    record.extend((body.len() as u32).to_be_bytes());
    let info = format!(
        "StarDict's dict ifo file\nversion=3.0.0\nbookname=Pocket\nwordcount={count}\nidxfilesize={}\nsametypesequence=m\n",
        count * record.len()
    );
    fs::create_dir_all(state).unwrap();
    fs::write(state.join(stem).with_extension("ifo"), info).unwrap();
    fs::write(state.join(stem).with_extension("idx"), record.repeat(count)).unwrap();
    fs::write(state.join(stem).with_extension("dict"), body).unwrap();

    // Render the known definition independently of filesystem lookup.
    let mut expected = framebuffer().unwrap();
    overlay.command(Select, reader, &expected, FONT, |_| Ok(Some(body.into())));
    assert!(overlay.draw(reader, &mut expected, FONT).unwrap());
    checksum(&expected)
}

#[test]
fn tools_stay_within_a_small_additional_heap_budget() {
    let dir = fixture();
    let mut frame = framebuffer().unwrap();
    let session = Session::open(Some(dir.path()), &frame, |_| {}).unwrap();
    let reader = session.reader();
    let state = dir.path().join("Sinopia");
    const WORDS: usize = 250_000;
    let expected = dictionary(&state, "dictionary", reader, WORDS, &"a".repeat(8192));
    // Measure incremental allocations only. Excludes the open book, font,
    // framebuffer, fixture creation, stack, OS buffers and driver resources.
    let peak = allocation_counter::measure(|| {
        let mut tools = Tools::new(Some(&state));
        tools.event(reader.book_id(), reader.position(), Cause::Open);
        tools.open();
        tools.command(Down, reader, &frame, FONT);
        tools.command(Select, reader, &frame, FONT);
        let mut steps = 0;
        while tools.loading() {
            steps += 1;
            assert!(steps <= 4000);
            tools.advance(reader);
        }
        assert!(steps >= WORDS.div_ceil(64));
        tools.command(Select, reader, &frame, FONT);
        assert!(tools.draw(reader, &mut frame, FONT).unwrap());
        assert_eq!(checksum(&frame), expected);
        tools.event(reader.book_id(), reader.position(), Cause::Close);
        assert!(!tools.active());
    });
    println!(
        "Tools peak {} additional heap bytes, {} inline bytes",
        peak.bytes_max,
        size_of::<Tools>()
    );
    assert_eq!(peak.bytes_current, 0);
    assert!(peak.bytes_max <= 48 * 1024);
    assert!(size_of::<Tools>() <= 2048);
}

#[test]
fn both_readers_choose_the_second_dictionary_and_reuse_the_selection() {
    let card = fixture();
    let kindle = fixture();
    let sd = card.path().join("Sinopia");
    let host = kindle.path().join("state");
    let mut frame = framebuffer().unwrap();
    let mut session = Session::open(Some(card.path()), &frame, |_| {}).unwrap();
    let anchor = session.screen().anchor();
    let reader = session.reader();
    let id = reader.book_id();
    // A valid primary hit would mask a chooser that ignored Down.
    for root in [&sd, &host] {
        dictionary(root, "dictionary", reader, 1, "Wrong source.");
    }
    let expected = dictionary(&sd, "dictionary2", reader, 65, DEFINITION);
    dictionary(&host, "dictionary2", reader, 65, DEFINITION);
    let mut panel = Panel::default();
    render_screen(session.screen(), &mut frame).unwrap();
    panel.present(&frame).unwrap();
    session.presented();
    let down = Button::Page(Input::Next);
    for key in [
        Button::Tools,
        down,
        Middle,
        down,
        Middle,
        Middle,
        Middle,
        down,
        Middle,
        HoldMiddle,
    ] {
        session.press(&mut frame, &mut panel, key).unwrap();
        while session.tools().loading() {
            session.poll_tools(&mut frame, &mut panel).unwrap();
        }
    }
    assert_eq!(session.screen().anchor(), anchor);
    assert_eq!(session.tools().totals().turns, 0);
    drop(session);

    let mut simulator = Panel::default();
    let result = Library::open(&kindle.path().join("Books"), &host)
        .unwrap()
        .run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut simulator,
            [
                Select, Up, Down, Select, Down, Select, Select, Select, Down, Select, Back,
            ],
        )
        .unwrap();
    assert_eq!(result, Some(anchor));
    // Skip Kindle's initial library. On a page without links the SD reader
    // omits Notes & links, while Kindle always offers the chapter list.
    // Verify both menus independently, then compare every dictionary frame.
    let frames = panel.0;
    let kindle = &simulator.0[1..];
    assert_eq!(frames.len(), 12);
    assert_eq!(frames[0], kindle[0]);
    for (trace, labels) in [
        (&frames[..], &["Statistics", "Dictionary", "Back"][..]),
        (
            kindle,
            &["Statistics", "Dictionary", "Notes & links", "Back"][..],
        ),
    ] {
        for focus in 0..=1 {
            sinopia_core::controls::draw_list(&mut frame, FONT, "Reading tools", labels, focus)
                .unwrap();
            assert_eq!(trace[focus + 1], checksum(&frame));
        }
    }
    assert_eq!(frames[3..], kindle[3..]);
    assert_ne!(frames[3], frames[4]);
    assert_eq!(frames[7], expected);
    assert_eq!(frames[8], frames[6]);
    assert_ne!(frames[9], frames[6]);
    assert_ne!(frames[10], expected);
    assert_eq!(frames[11], frames[0]);
    for root in [&host, &sd] {
        assert!(!root.join(format!("{id}.position")).exists());
        let mut tools = Tools::new(Some(root));
        tools.event(id, anchor, Cause::Open);
        assert_eq!(tools.totals().turns, 0);
    }
}

#[test]
fn both_readers_show_the_same_definition_and_reopen_at_the_only_turn() {
    let card = fixture();
    let kindle = fixture();
    let sd = card.path().join("Sinopia");
    let host = kindle.path().join("state");
    let books = kindle.path().join("Books");
    let mut frame = framebuffer().unwrap();
    let mut session = Session::open(Some(card.path()), &frame, |_| {}).unwrap();
    assert!(session.path().is_some());
    let mut panel = Panel::default();
    render_screen(session.screen(), &mut frame).unwrap();
    panel.present(&frame).unwrap();
    session.presented();
    let next = Button::Page(Input::Next);
    session.press(&mut frame, &mut panel, next).unwrap();
    let reader = session.reader();
    let id = reader.book_id();
    let anchor = reader.position();
    let expected = dictionary(&sd, "dictionary", reader, 130, DEFINITION);
    dictionary(&host, "dictionary", reader, 130, DEFINITION);
    for key in [
        Button::Tools,
        Middle,
        HoldMiddle,
        Button::Tools,
        next,
        Middle,
        Middle,
        HoldMiddle,
    ] {
        session.press(&mut frame, &mut panel, key).unwrap();
        while session.tools().loading() {
            session.poll_tools(&mut frame, &mut panel).unwrap();
        }
    }
    assert_eq!(session.reader().position(), anchor);
    for key in [Middle, next, Middle] {
        session.press(&mut frame, &mut panel, key).unwrap();
    }
    assert_eq!(session.screen().size(), PROFILE.font_size + 1);
    assert_eq!(session.screen().anchor(), anchor);
    let enlarged = checksum(&frame);
    drop(session);
    let mut simulator = Panel::default();
    let mut library = Library::open(&books, &host).unwrap();
    let result = library
        .run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut simulator,
            [
                Select, Right, Up, Select, Back, Up, Down, Select, Select, Back, Menu, Right,
                Select,
            ],
        )
        .unwrap();
    assert_eq!(result, Some(anchor));
    for frames in [&panel.0[..], &simulator.0[1..]] {
        // Open, turn, tools, statistics, page, tools, dictionary row,
        // loading, selection, definition, page, Aa, preview, reflow.
        assert_eq!(frames.len(), 14);
        assert_ne!(frames[0], frames[1]);
        assert_ne!(frames[2], frames[3]);
        assert_eq!(frames[4], frames[1]);
        assert_eq!(frames[9], expected);
        assert_eq!(frames[10], frames[1]);
        assert_ne!(frames[1], enlarged);
        assert_eq!(frames[13], enlarged);
    }
    assert_eq!(panel.0[1], simulator.0[2]);
    let record = format!("{id}.position");
    assert_eq!(
        fs::read(sd.join(&record)).unwrap(),
        fs::read(host.join(&record)).unwrap()
    );
    for state in [&host, &sd] {
        let mut tools = Tools::new(Some(state));
        tools.event(id, anchor, Cause::Open);
        assert_eq!(tools.totals().turns, 1);
        assert_eq!(tools.totals().sessions, 1);
    }
    let resumed = Session::open(Some(card.path()), &frame, |_| {}).unwrap();
    assert_eq!(resumed.screen().anchor(), anchor);
    render_screen(resumed.screen(), &mut frame).unwrap();
    assert_eq!(checksum(&frame), enlarged);
    assert_eq!(
        Library::open(&books, &host)
            .unwrap()
            .run(PROFILE, FONT, &Limits::embedded(), &mut simulator, [Select])
            .unwrap(),
        Some(anchor)
    );
    assert_eq!(simulator.0.last(), Some(&enlarged));
}

// Precompute the page from the exact source location in the chosen face,
// independently of the menu, records and display adapters.
fn sans_reference(anchor: sinopia_core::ReadingPosition) -> u32 {
    use sinopia_core::{Publication, TextStyle, View};
    use sinopia_device::typography::SANS;
    let mut frame = framebuffer().unwrap();
    let source = include_bytes!("../../../examples/the-tide-clock.epub");
    let book = Publication::with_limits(&source[..], Limits::embedded().epub).unwrap();
    let mut reader = TextReader::from_publication(
        book.into(),
        anchor.chapter.unwrap() as usize,
        SANS,
        &frame,
        TextStyle {
            font_size: 25,
            margin: 30,
            line_gap: 7,
        },
    )
    .unwrap();
    assert!(reader.try_restore_position(anchor).unwrap());
    reader.render(&mut frame);
    checksum(&frame)
}

#[test]
fn customized_type_survives_cancellation_and_restart_on_both_hosts() {
    let card = fixture();
    let kindle = fixture();
    let sd = card.path().join("Sinopia");
    let state = kindle.path().join("state");
    let books = kindle.path().join("Books");
    let mut frame = framebuffer().unwrap();
    let mut panel = Panel::default();
    let mut session = Session::open(Some(card.path()), &frame, |_| {}).unwrap();
    assert!(session.path().is_some());
    render_screen(session.screen(), &mut frame).unwrap();
    panel.present(&frame).unwrap();
    session.presented();
    let up = Button::Page(Input::Previous);
    let down = Button::Page(Input::Next);
    let field = Button::Tools;
    session.press(&mut frame, &mut panel, down).unwrap();
    let anchor = session.screen().anchor();
    let id = session.reader().book_id();
    let record = format!("{id}.position");
    let saved = fs::read(sd.join(&record)).unwrap();
    let serif = checksum(&frame);
    let expected = sans_reference(anchor);
    assert_ne!(serif, expected);
    // Size +1, switch face, margin -1 and line gap +1, then apply.
    for key in [Middle, down, field, down, field, up, field, down, Middle] {
        session.press(&mut frame, &mut panel, key).unwrap();
    }
    assert_eq!(session.screen().anchor(), anchor);
    assert_eq!(checksum(&frame), expected);
    for key in [Middle, field, down, HoldMiddle] {
        session.press(&mut frame, &mut panel, key).unwrap();
    }
    assert_eq!(checksum(&frame), expected);
    drop(session);
    let reopened = Session::open(Some(card.path()), &frame, |_| {}).unwrap();
    assert_eq!(reopened.screen().anchor(), anchor);
    render_screen(reopened.screen(), &mut frame).unwrap();
    assert_eq!(checksum(&frame), expected);

    for keys in [
        &[
            Select, Right, Menu, Right, Down, Right, Down, Left, Down, Right, Select, Menu, Down,
            Right, Back,
        ][..],
        &[Select],
    ] {
        let mut display = Panel::default();
        let mut library = Library::open(&books, &state).unwrap();
        assert_eq!(
            library
                .run(
                    PROFILE,
                    FONT,
                    &Limits::embedded(),
                    &mut display,
                    keys.iter().copied()
                )
                .unwrap(),
            Some(anchor)
        );
        assert_eq!(display.0.last(), Some(&expected));
    }
    for root in [&sd, &state] {
        assert_eq!(fs::read(root.join(&record)).unwrap(), saved);
        assert!(!root.join(&record).with_extension("bak").exists());
        let mut tools = Tools::new(Some(root));
        tools.event(id, anchor, Cause::Open);
        assert_eq!(tools.totals().turns, 1);
    }
}

#[test]
fn shelf_find_cancels_wraps_and_retains_only_a_bounded_window() {
    use sinopia_core::controls::Change;
    use sinopia_device::shelf::Actions;
    use sinopia_storage::library::{
        EpubFiles, EpubShelf,
        marks::{self, Marks},
    };
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    // Native filesystem order differs across hosts. Place the sole readable
    // publication in window four after enumerating the slots.
    for n in 0..20 {
        fs::write(dir.path().join(format!("{n}.epub")), b"unreadable").unwrap();
    }
    let paths = EpubFiles::open(dir.path())
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let sample = include_bytes!("../../../examples/the-tide-clock.epub");
    fs::write(&paths[17], sample).unwrap();
    let id = sinopia_core::Publication::open(&sample[..])
        .unwrap()
        .book_id();
    marks::save(
        &state,
        id,
        Marks {
            favourite: true,
            finished: false,
        },
    )
    .unwrap();
    let mut frame = framebuffer().unwrap();
    let peak = allocation_counter::measure(|| {
        let mut shelf = EpubShelf::<5>::open(dir.path(), None).unwrap();
        let mut actions = Actions::new(&state);
        actions.refresh(&shelf);
        let search = |actions: &mut Actions, shelf: &mut EpubShelf<5>, index| {
            assert_eq!(actions.open(shelf), Change::Opened);
            for _ in 0..index {
                assert_eq!(actions.command(Down, shelf), Change::Redraw);
            }
            actions.command(Select, shelf)
        };
        assert_eq!(search(&mut actions, &mut shelf, 3), Change::Redraw);
        actions.draw(&mut frame, FONT).unwrap();
        assert_eq!(actions.command(Back, &mut shelf), Change::Closed);
        assert_eq!(shelf.selected().unwrap().locations[0], paths[0]);
        // Restart after cancelling, with one new metadata window per Select.
        assert_eq!(search(&mut actions, &mut shelf, 3), Change::Redraw);
        assert_eq!(actions.command(Select, &mut shelf), Change::Redraw);
        assert_eq!(shelf.page_number(), 1);
        assert_eq!(actions.command(Select, &mut shelf), Change::Closed);
        assert_eq!(shelf.selected().unwrap().id, Some(id));
        assert_eq!(actions.status(shelf.focus(), ""), "Favourite");
        assert_eq!(search(&mut actions, &mut shelf, 1), Change::Closed);
        assert_eq!(actions.status(shelf.focus(), ""), "Fav · Done");
        assert!(shelf.step(Input::Next).unwrap());
        assert_eq!(search(&mut actions, &mut shelf, 4), Change::Redraw);
        for _ in 0..2 {
            actions.command(Select, &mut shelf);
        }
        assert!(!actions.active());
        assert_eq!(shelf.selected().unwrap().id, Some(id));
        // A full pass with no other unfinished books preserves focus.
        assert_eq!(search(&mut actions, &mut shelf, 5), Change::Redraw);
        for _ in 0..2 {
            assert_eq!(actions.command(Select, &mut shelf), Change::Redraw);
        }
        assert_eq!(actions.command(Select, &mut shelf), Change::Closed);
        assert_eq!(shelf.selected().unwrap().id, Some(id));
    });
    println!("Shelf find peak {} heap bytes", peak.bytes_max);
    assert_eq!(peak.bytes_current, 0);
    assert!(peak.bytes_max <= 128 * 1024);
}

#[test]
fn both_shelves_manage_marks_without_changing_the_reading_session() {
    use sinopia_storage::library::marks::{self, Marks};
    use std::{cell::RefCell, rc::Rc};
    let card = fixture();
    let kindle = fixture();
    let sd = card.path().join("Sinopia");
    let host = kindle.path().join("state");
    let books = kindle.path().join("Books");
    let mut frame = framebuffer().unwrap();
    let mut panel = Panel::default();
    let mut session = Session::open(Some(card.path()), &frame, |_| {}).unwrap();
    render_screen(session.screen(), &mut frame).unwrap();
    session.presented();
    let next = Button::Page(Input::Next);
    session.press(&mut frame, &mut panel, next).unwrap();
    let anchor = session.screen().anchor();
    let page = checksum(&frame);
    let id = session.reader().book_id();
    session.press(&mut frame, &mut panel, HoldMiddle).unwrap();
    let record = format!("{id}.position");
    let saved = fs::read(sd.join(&record)).unwrap();
    let stats = sd.join(format!("statistics/{id}.txt"));
    let before = fs::read(&stats).unwrap();
    let tools = Button::Tools;
    for key in [
        tools, Middle, tools, next, Middle, tools, next, next, Middle, HoldMiddle,
    ] {
        session.press(&mut frame, &mut panel, key).unwrap();
        assert!(session.library_open());
        assert_eq!(session.screen().anchor(), anchor);
    }
    assert_eq!(fs::read(&stats).unwrap(), before);
    assert_eq!(fs::read(sd.join(&record)).unwrap(), saved);
    session.press(&mut frame, &mut panel, HoldMiddle).unwrap();
    assert_eq!(checksum(&frame), page);

    let mut simulator = Panel::default();
    let mut library = Library::open(&books, &host).unwrap();
    let trace = Rc::new(RefCell::new(Vec::new()));
    let observer = trace.clone();
    library.on_event(move |_, _, cause| observer.borrow_mut().push(cause));
    let commands = [
        Select, Right, Back, Menu, Select, Menu, Down, Select, Menu, Down, Down, Select, Back,
        Select,
    ];
    let result = library
        .run(PROFILE, FONT, &Limits::embedded(), &mut simulator, commands)
        .unwrap();
    assert_eq!(result, Some(anchor));
    assert_eq!(
        &*trace.borrow(),
        &[
            Cause::Open,
            Cause::Turn,
            Cause::Hidden,
            Cause::Shown,
            Cause::Close
        ]
    );
    assert_eq!(simulator.0.last(), Some(&page));
    assert_eq!(fs::read(host.join(&record)).unwrap(), saved);
    for state in [&sd, &host] {
        assert_eq!(
            marks::load(state, id).unwrap(),
            Marks {
                favourite: true,
                finished: true
            }
        );
    }
}

#[test]
fn statistics_pages_share_one_visibility_interval_and_keep_the_turn() {
    use std::{cell::RefCell, rc::Rc};
    let card = fixture();
    let kindle = fixture();
    let sd = card.path().join("Sinopia");
    let host = kindle.path().join("state");
    let mut frame = framebuffer().unwrap();
    let mut panel = Panel::default();
    let mut session = Session::open(Some(card.path()), &frame, |_| {}).unwrap();
    render_screen(session.screen(), &mut frame).unwrap();
    panel.present(&frame).unwrap();
    session.presented();
    let down = Button::Page(Input::Next);
    let up = Button::Page(Input::Previous);
    session.press(&mut frame, &mut panel, down).unwrap();
    let anchor = session.screen().anchor();
    let id = session.reader().book_id();
    let path = format!("{id}.position");
    let progress = fs::read(sd.join(&path)).unwrap();
    session
        .press(&mut frame, &mut panel, Button::Tools)
        .unwrap();
    let hidden = session.tools().totals();
    let checkpoint = sd.join(format!("statistics/{id}.txt"));
    let saved = fs::read(&checkpoint).unwrap();
    for key in [Middle, down, up] {
        session.press(&mut frame, &mut panel, key).unwrap();
        assert_eq!(session.tools().totals(), hidden);
        assert_eq!(fs::read(&checkpoint).unwrap(), saved);
    }
    session.press(&mut frame, &mut panel, HoldMiddle).unwrap();
    assert_eq!(session.screen().anchor(), anchor);
    assert_eq!(fs::read(sd.join(&path)).unwrap(), progress);
    let mut library = Library::open(&kindle.path().join("Books"), &host).unwrap();
    let trace = Rc::new(RefCell::new(Vec::new()));
    let observer = trace.clone();
    library.on_event(move |_, _, cause| observer.borrow_mut().push(cause));
    let mut simulator = Panel::default();
    let result = library
        .run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut simulator,
            [Select, Right, Up, Select, Down, Up, Back],
        )
        .unwrap();
    assert_eq!(result, Some(anchor));
    assert_eq!(
        &*trace.borrow(),
        &[
            Cause::Open,
            Cause::Turn,
            Cause::Hidden,
            Cause::Shown,
            Cause::Close
        ]
    );
    assert_eq!(fs::read(host.join(path)).unwrap(), progress);
    // Initial page, turned page, tools, book, session, book, turned page.
    // Compare timed summaries only within the same reading session.
    for frames in [&panel.0[..], &simulator.0[1..]] {
        assert_eq!(frames.len(), 7);
        assert_ne!(frames[3], frames[4]);
        assert_eq!(frames[3], frames[5]);
        assert_eq!(frames[1], frames[6]);
    }
    assert_eq!(panel.0.last(), simulator.0.last());
    for root in [&host, &sd] {
        let mut scan = sinopia_device::overview::OverviewScan::open(root).unwrap();
        assert!(scan.advance(16).unwrap());
        let sum = scan.overview();
        assert_eq!(
            (sum.books, sum.totals.sessions, sum.totals.turns),
            (1, 1, 1)
        );
    }
}

#[test]
fn chapter_page_jump_resumes_the_same_passage_without_a_turn_on_both_hosts() {
    use sinopia_core::{Jump, ProgressStore};
    use sinopia_storage::FileProgressStore;
    use std::{cell::RefCell, rc::Rc};

    let card = tempfile::tempdir().unwrap();
    let books = card.path().join("Books");
    fs::create_dir(&books).unwrap();
    fs::write(
        books.join("harbours.epub"),
        include_bytes!("fixtures/chapters.epub"),
    )
    .unwrap();
    let sd = card.path().join("Sinopia");
    let host = card.path().join("state");
    let mut frame = framebuffer().unwrap();
    let mut scan = Jump::chapter_page(4, 3);
    let id = {
        let session = Session::open(Some(card.path()), &frame, |_| {}).unwrap();
        while !scan.advance(session.reader()).unwrap() {}
        session.reader().book_id()
    };
    let anchor = scan.position().unwrap();
    assert_eq!(anchor.chapter, Some(4));
    assert_ne!(anchor.byte_offset, 0);
    for folder in [&sd, &host] {
        FileProgressStore::new(folder).save(id, anchor).unwrap();
    }
    let mut session = Session::open(Some(card.path()), &frame, |_| {}).unwrap();
    assert_eq!(session.screen().anchor(), anchor);
    assert_eq!(session.reader().progress().page, 3);
    render_screen(session.screen(), &mut frame).unwrap();
    session.presented();
    assert_eq!(session.tools().totals().turns, 0);
    let trace = Rc::new(RefCell::new(Vec::new()));
    let observer = trace.clone();
    let mut library = Library::open(&books, &host).unwrap();
    library.on_event(move |_, _, cause| observer.borrow_mut().push(cause));
    let mut panel = Panel::default();
    assert_eq!(
        library
            .run(PROFILE, FONT, &Limits::embedded(), &mut panel, [Select])
            .unwrap(),
        Some(anchor)
    );
    assert_eq!(*trace.borrow(), [Cause::Open, Cause::Close]);
    assert_eq!(panel.0.last(), Some(&checksum(&frame)));
    for folder in [&sd, &host] {
        assert_eq!(
            FileProgressStore::new(folder).load(id).unwrap(),
            Some(anchor)
        );
        assert!(!folder.join(format!("{id}.bak")).exists());
    }
}
