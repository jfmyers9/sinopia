//! Exercises the dictionary handoff without a window server or downloads.
use sinopia_core::{
    Frame, Input, PixelFormat, Publication, ReadingPosition, TextReader, TextStyle, View,
    controls::{Change, Command, ReaderScreen},
    dictionary::{DictionaryOverlay, LookupError, StarDict},
};
use sinopia_storage::FileReader;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const FONT: &[u8] = include_bytes!("../assets/fonts/LiberationSerif-Regular.ttf");
const WORD: &str = "Cafe\u{301}";

struct Fixture(PathBuf);

impl Fixture {
    fn write(definition: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("sinopia-dictionary-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let fixture = Self(dir);
        let (mut idx, mut dict) = (Vec::new(), Vec::new());
        for (word, body) in [
            ("broken", &[0xff][..]),
            ("cafe\u{301}", definition.as_bytes()),
        ] {
            idx.extend_from_slice(word.as_bytes());
            idx.push(0);
            idx.extend_from_slice(&(dict.len() as u32).to_be_bytes());
            idx.extend_from_slice(&(body.len() as u32).to_be_bytes());
            dict.extend_from_slice(body);
        }
        let ifo = format!(
            "StarDict's dict ifo file\nversion=3.0.0\nbookname=Test\nwordcount=2\nidxfilesize={}\nsametypesequence=m\n",
            idx.len()
        );
        for (ext, bytes) in [("ifo", ifo.as_bytes()), ("idx", &idx), ("dict", &dict)] {
            fs::write(fixture.path(ext), bytes).unwrap();
        }
        fixture
    }

    fn path(&self, ext: &str) -> PathBuf {
        self.0.join("test").with_extension(ext)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn open_local(ifo: &Path) -> StarDict<FileReader, FileReader> {
    let open = |path: &Path| FileReader::from(File::open(path).unwrap());
    StarDict::open(
        open(ifo),
        open(&ifo.with_extension("idx")),
        open(&ifo.with_extension("dict")),
    )
    .unwrap()
}

#[test]
fn button_lookup_restores_the_same_pixels_and_interior_anchor_in_both_orientations() {
    let long_definition: String = (1..=35)
        .map(|n| format!("{n}. A place to read with a cup of coffee.\n"))
        .collect();
    let fixture = Fixture::write(&long_definition);
    let dictionary = open_local(&fixture.path("ifo"));
    let source = format!(
        "{}“{WORD},” — absent; broken.\n{}",
        "Earlier page.\n".repeat(65),
        "Later page.\n".repeat(65)
    );
    let at = source.find(WORD).unwrap();
    let anchor = ReadingPosition {
        chapter: None,
        byte_offset: (at + 3) as u64,
    };
    for (width, height) in [(480, 800), (800, 480)] {
        let mut frame = Frame::with_format(width, height, PixelFormat::Mono1, 48_000).unwrap();
        let buffer = frame.pixels().as_ptr();
        let reader = TextReader::new(source.as_str(), FONT, &frame, TextStyle::new(24)).unwrap();
        let mut screen = ReaderScreen::new(reader, FONT, 24);
        assert_eq!(screen.restore(anchor), Ok(true));
        let page_start = screen.reader().page_range().start;
        let page_number = screen.reader().page_number();
        assert!(page_start > 0 && page_start < at);
        screen.render(&mut frame, FONT).unwrap();
        let original = frame.pixels().to_vec();

        let mut overlay = DictionaryOverlay::default();
        let mut turns = 0;
        let mut send = |command,
                        modal: &mut DictionaryOverlay,
                        frame: &Frame,
                        screen: &mut ReaderScreen<'_>| {
            let change = modal
                .command(command, screen.reader(), frame, FONT, |word| {
                    dictionary.lookup(word)
                })
                .unwrap_or_else(|| screen.handle(command, frame).unwrap());
            // Same turn/save gate as the desktop ReadingView.
            turns += usize::from(change == Change::Turned);
            change
        };

        for (word, outcome) in [
            (WORD, Ok(Some(long_definition.clone()))),
            ("absent", Ok(None)),
            ("broken", Err(LookupError::Definition)),
        ] {
            assert_eq!(overlay.open(screen.reader()), Change::Opened);
            assert_eq!(overlay.open(screen.reader()), Change::None);
            let mut previous = page_start;
            while overlay.selected_word(screen.reader()) != Some(word) {
                assert_eq!(
                    send(Command::Right, &mut overlay, &frame, &mut screen),
                    Change::Redraw
                );
                assert!(overlay.selected_range(screen.reader()).unwrap().start > previous);
                previous = overlay.selected_range(screen.reader()).unwrap().start;
            }
            let start = source.find(word).unwrap();
            assert_eq!(
                overlay.selected_range(screen.reader()),
                Some(start..start + word.len())
            );
            assert_eq!(dictionary.lookup(word), outcome);
            assert!(overlay.draw(screen.reader(), &mut frame, FONT).unwrap());
            let selection = frame.pixels().to_vec();
            assert!(selection != original, "selection must underline the word");
            assert_eq!(
                send(Command::Select, &mut overlay, &frame, &mut screen),
                Change::Redraw
            );
            assert!(overlay.draw(screen.reader(), &mut frame, FONT).unwrap());
            assert!(
                frame.pixels() != selection,
                "definition must cover the page"
            );
            if word == WORD {
                let first = frame.pixels().to_vec();
                assert_eq!(
                    send(Command::Down, &mut overlay, &frame, &mut screen),
                    Change::Redraw
                );
                overlay.draw(screen.reader(), &mut frame, FONT).unwrap();
                assert!(
                    frame.pixels() != first,
                    "scrolling must show the next lines"
                );
                assert_eq!(
                    send(Command::Up, &mut overlay, &frame, &mut screen),
                    Change::Redraw
                );
                overlay.draw(screen.reader(), &mut frame, FONT).unwrap();
                assert!(
                    frame.pixels() == first,
                    "scrolling back must restore the definition"
                );
            }
            assert_eq!(
                send(
                    Command::Turn(Input::Next),
                    &mut overlay,
                    &frame,
                    &mut screen
                ),
                Change::None
            );
            assert_eq!(
                send(Command::Back, &mut overlay, &frame, &mut screen),
                Change::Closed
            );
            assert_eq!(screen.anchor(), anchor);
            assert_eq!(screen.reader().page_number(), page_number);
            assert!(!overlay.draw(screen.reader(), &mut frame, FONT).unwrap());
            screen.render(&mut frame, FONT).unwrap();
            assert!(
                frame.pixels() == original,
                "return must restore the original page"
            );
            assert_eq!(frame.pixels().as_ptr(), buffer);
            assert_eq!(frame.pixels().len(), 48_000);
        }

        assert_eq!(overlay.open(screen.reader()), Change::Opened);
        assert_eq!(
            send(Command::Left, &mut overlay, &frame, &mut screen),
            Change::None
        );
        let first_word = overlay.selected_range(screen.reader());
        assert_eq!(
            send(Command::Down, &mut overlay, &frame, &mut screen),
            Change::Redraw
        );
        assert_eq!(
            send(Command::Up, &mut overlay, &frame, &mut screen),
            Change::Redraw
        );
        assert_eq!(overlay.selected_range(screen.reader()), first_word);
        assert_eq!(
            send(Command::Back, &mut overlay, &frame, &mut screen),
            Change::Closed
        );
        assert_eq!(turns, 0);
        assert_eq!(screen.handle(Command::Right, &frame), Ok(Change::Turned));
        assert_eq!(screen.handle(Command::Left, &frame), Ok(Change::Turned));
        screen.render(&mut frame, FONT).unwrap();
        assert!(
            frame.pixels() == original,
            "return must restore the original page"
        );
    }
}

#[test]
fn selection_uses_chapter_local_offsets_on_a_later_streamed_epub_page() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/the-tide-clock.epub");
    let book = Publication::open(FileReader::from(File::open(path).unwrap())).unwrap();
    let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
    let mut reader =
        TextReader::from_publication(book.into(), 0, FONT, &frame, TextStyle::new(40)).unwrap();
    assert!(reader.try_turn(Input::Next).unwrap());
    let position = reader.position();
    let mut overlay = DictionaryOverlay::default();
    assert_eq!(overlay.open(&reader), Change::Opened);
    let range = overlay.selected_range(&reader).unwrap();
    let page = reader.page_range();
    assert!(page.start > 0 && range.start >= page.start && range.end <= page.end);
    assert_eq!(
        overlay.selected_word(&reader),
        reader
            .page_text()
            .get(range.start - page.start..range.end - page.start),
    );
    assert_eq!(reader.position(), position);
}
