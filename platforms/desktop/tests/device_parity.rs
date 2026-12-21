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

const FONT: &[u8] = include_bytes!("../assets/fonts/LiberationSerif-Regular.ttf");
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
fn dictionary(state: &Path, reader: &TextReader<'_>, count: usize, body: &str) -> u32 {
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
    fs::write(state.join("dictionary.ifo"), info).unwrap();
    fs::write(state.join("dictionary.idx"), record.repeat(count)).unwrap();
    fs::write(state.join("dictionary.dict"), body).unwrap();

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
    let expected = dictionary(&state, reader, WORDS, &"a".repeat(8192));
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
    let expected = dictionary(&sd, reader, 130, DEFINITION);
    dictionary(&host, reader, 130, DEFINITION);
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
