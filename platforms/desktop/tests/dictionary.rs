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

const FONT: &[u8] = sinopia_fonts::SERIF;
const SANS: &[u8] = sinopia_fonts::SANS;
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
        self.0.join("dictionary").with_extension(ext)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn open_local(ifo: &Path) -> StarDict<FileReader, FileReader> {
    let open = |path: &Path| FileReader::from(File::open(path).unwrap());
    let mut job = StarDict::begin_open(
        open(ifo),
        open(&ifo.with_extension("idx")),
        open(&ifo.with_extension("dict")),
        1024,
    )
    .unwrap();
    assert!(!job.step(1).unwrap());
    assert!(job.step(1).unwrap());
    job.finish().unwrap()
}

#[test]
fn maximum_word_count_fits_the_sparse_index_heap_budget() {
    const WORDS: usize = 250_000;
    const CHECKPOINT_BYTES: usize = WORDS.div_ceil(64) * size_of::<u32>();
    // Generate outside the measured interval. Slice readers borrow the fixture.
    let index = b"sea\0\0\0\0\0\0\0\0\x01".repeat(WORDS);
    let meta = format!(
        "StarDict's dict ifo file\nversion=3.0.0\nbookname=Sea\nwordcount={WORDS}\nidxfilesize={}\nsametypesequence=m\n",
        index.len()
    );
    let begin = |limit| StarDict::begin_open(meta.as_bytes(), index.as_slice(), &b"x"[..], limit);
    for (budget, peak) in [(meta.len() - 1, 0), (CHECKPOINT_BYTES - 1, meta.len())] {
        let failed = allocation_counter::measure(|| {
            assert_eq!(begin(budget).err(), Some(LookupError::Limit));
        });
        assert!(failed.bytes_max <= peak as u64);
        assert_eq!(failed.bytes_current, 0);
    }

    let cancelled = allocation_counter::measure(|| {
        let mut job = begin(CHECKPOINT_BYTES).unwrap();
        assert!(!job.step(65).unwrap());
    });
    assert_eq!(cancelled.bytes_current, 0);

    let mut inline_bytes = 0;
    let completed = allocation_counter::measure(|| {
        let mut job = begin(CHECKPOINT_BYTES).unwrap();
        inline_bytes = size_of_val(&job);
        while !job.step(31).unwrap() {}
        assert_eq!(job.remaining(), 0);
        std::hint::black_box(job.finish().unwrap());
    });
    println!(
        "StarDict open: {} peak heap bytes, {inline_bytes} inline bytes",
        completed.bytes_max
    );
    assert!(inline_bytes <= 2560);
    for measured in [cancelled, completed] {
        assert!(measured.bytes_max <= CHECKPOINT_BYTES as u64);
        assert_eq!(measured.bytes_current, 0);
        // One metadata buffer and one reservation for the entire sparse index.
        assert!(measured.count_total <= 2);
    }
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

        assert_eq!(overlay.open(screen.reader()), Change::Opened);
        assert_eq!(overlay.open(screen.reader()), Change::None);
        for (word, outcome) in [
            (WORD, Ok(Some(long_definition.clone()))),
            ("absent", Ok(None)),
            ("broken", Err(LookupError::Definition)),
        ] {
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
                send(Command::Select, &mut overlay, &frame, &mut screen),
                Change::Redraw
            );
            assert_eq!(overlay.selected_word(screen.reader()), Some(word));
            assert_eq!(
                overlay.selected_range(screen.reader()),
                Some(start..start + word.len())
            );
            assert!(overlay.draw(screen.reader(), &mut frame, FONT).unwrap());
            assert!(frame.pixels() == selection, "return to the same underline");
            assert_eq!(screen.anchor(), anchor);
            assert_eq!(screen.reader().page_number(), page_number);
            assert_eq!(frame.pixels().as_ptr(), buffer);
            assert_eq!(frame.pixels().len(), 48_000);
        }
        assert_eq!(
            send(Command::Back, &mut overlay, &frame, &mut screen),
            Change::Closed
        );
        assert!(!overlay.draw(screen.reader(), &mut frame, FONT).unwrap());
        screen.render(&mut frame, FONT).unwrap();
        assert!(
            frame.pixels() == original,
            "return must restore the original page"
        );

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
fn desktop_and_device_tools_show_the_same_second_lookup_and_close_only_on_back() {
    let fixture = Fixture::write("Coffee house.");
    let dictionary = open_local(&fixture.path("ifo"));
    let mut tools = sinopia_device::Tools::new(Some(&fixture.0));
    let mut overlay = DictionaryOverlay::default();
    let frame = || Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
    let (mut desktop, mut device) = (frame(), frame());
    let text = format!("{WORD} absent");
    let reader = TextReader::new(text.as_str(), FONT, &desktop, TextStyle::new(24)).unwrap();
    let anchor = reader.position();
    assert_eq!(overlay.open(&reader), Change::Opened);
    assert_eq!(tools.open(), Change::Opened);
    for key in [Command::Down, Command::Select] {
        assert_eq!(tools.command(key, &reader, &device, FONT), Change::Redraw);
    }
    while tools.loading() {
        tools.advance(&reader);
    }
    for key in [
        Command::Select,
        Command::Select,
        Command::Down,
        Command::Select,
        Command::Back,
    ] {
        let expected = if key == Command::Back {
            Change::Closed
        } else {
            Change::Redraw
        };
        assert_eq!(
            overlay.command(key, &reader, &desktop, FONT, |word| dictionary.lookup(word)),
            Some(expected)
        );
        assert_eq!(tools.command(key, &reader, &device, FONT), expected);
        assert_eq!(
            overlay.draw(&reader, &mut desktop, FONT).unwrap(),
            key != Command::Back
        );
        assert_eq!(
            tools.draw(&reader, &mut device, FONT).unwrap(),
            key != Command::Back
        );
        assert!(desktop.pixels() == device.pixels());
        assert_eq!(reader.position(), anchor);
    }
    assert!(!tools.active());
    assert_eq!(tools.totals().turns, 0);
}

#[test]
fn small_panel_shows_scroll_edges_and_restarts_a_repeated_lookup_at_the_top() {
    for (format, ui) in [(PixelFormat::Mono1, FONT), (PixelFormat::Gray8, SANS)] {
        let mut frame = Frame::with_format(144, 144, format, 144 * 144).unwrap();
        let reader = TextReader::new("Sea sky", FONT, &frame, TextStyle::new(16)).unwrap();
        let position = reader.position();
        let mut overlay = DictionaryOverlay::default();
        assert_eq!(overlay.open(&reader), Change::Opened);
        let mut queries = Vec::new();
        let mut press = |key, overlay: &mut DictionaryOverlay, frame: &Frame| {
            overlay
                .command(key, &reader, frame, ui, |word| {
                    queries.push(word.to_owned());
                    // Identical rows isolate the footer as the only visible difference.
                    Ok(Some("H\n".repeat(12)))
                })
                .unwrap()
        };
        let render = |overlay: &DictionaryOverlay, frame: &mut Frame| {
            assert!(overlay.draw(&reader, frame, ui).unwrap());
            frame.pixels().to_vec()
        };
        let selected = render(&overlay, &mut frame);
        assert_eq!(press(Command::Select, &mut overlay, &frame), Change::Redraw);
        assert_eq!(press(Command::Up, &mut overlay, &frame), Change::None);
        let top = render(&overlay, &mut frame);
        assert_eq!(press(Command::Down, &mut overlay, &frame), Change::Redraw);
        let middle = render(&overlay, &mut frame);
        assert!(middle != top);
        // Twelve lines fit exactly on three or four panels with these faces.
        for _ in 0..2 {
            if press(Command::Down, &mut overlay, &frame) == Change::None {
                break;
            }
        }
        assert_eq!(press(Command::Down, &mut overlay, &frame), Change::None);
        let bottom = render(&overlay, &mut frame);
        assert!(bottom != top && bottom != middle);
        assert_eq!(press(Command::Select, &mut overlay, &frame), Change::Redraw);
        assert!(render(&overlay, &mut frame) == selected);
        assert_eq!(press(Command::Select, &mut overlay, &frame), Change::Redraw);
        assert!(render(&overlay, &mut frame) == top);
        for key in [Command::Select, Command::Down, Command::Select] {
            assert_eq!(press(key, &mut overlay, &frame), Change::Redraw);
        }
        assert_eq!(press(Command::Back, &mut overlay, &frame), Change::Closed);
        assert_eq!(queries, ["Sea", "Sea", "sky"]);
        assert_eq!(reader.position(), position);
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

// Each short numbered line includes an H, giving one continuous band of
// ink. Count what was actually drawn, independently of the paging code.
fn body_ink(frame: &Frame) -> (usize, usize) {
    let inset = 2 * (frame.width().min(frame.height()) / 24);
    let mut bands = 0;
    let mut height = 0;
    let mut previous = false;
    for y in 3 * inset..frame.height() - 2 * inset {
        let ink = (2 * inset..frame.width() - 2 * inset).any(|x| frame.gray_at(x, y) < 255);
        bands += usize::from(ink && !previous);
        if ink && bands == 1 {
            height += 1;
        }
        previous = ink;
    }
    (bands, height)
}

fn page_definition(reader: &TextReader<'_>, frame: &mut Frame, ui: &[u8]) -> (usize, usize) {
    const LINES: usize = 29;
    let mut overlay = DictionaryOverlay::default();
    let page = reader.page_range();
    assert_eq!(overlay.open(reader), Change::Opened);
    let send = |overlay: &mut DictionaryOverlay, frame: &Frame, key| {
        overlay
            .command(key, reader, frame, ui, |word| {
                assert_eq!(word, WORD);
                Ok(Some((1..=LINES).map(|n| format!("H{n:02}\n")).collect()))
            })
            .unwrap()
    };
    assert_eq!(send(&mut overlay, frame, Command::Right), Change::Redraw);
    let selected = overlay.selected_range(reader);
    assert_eq!(overlay.selected_word(reader), Some(WORD));
    assert_eq!(send(&mut overlay, frame, Command::Select), Change::Redraw);
    assert_eq!(send(&mut overlay, frame, Command::Up), Change::None);
    assert!(overlay.draw(reader, frame, ui).unwrap());
    let (rows, height) = body_ink(frame);
    assert!((3..LINES).contains(&rows));
    let mut seen = rows;
    while seen < LINES {
        assert_eq!(send(&mut overlay, frame, Command::Down), Change::Redraw);
        assert!(overlay.draw(reader, frame, ui).unwrap());
        let (count, _) = body_ink(frame);
        assert_eq!(count, rows.min(LINES - seen));
        seen += count;
    }
    assert_eq!(send(&mut overlay, frame, Command::Down), Change::None);
    assert_eq!(
        send(&mut overlay, frame, Command::Turn(Input::Next)),
        Change::None
    );
    assert_eq!(overlay.selected_range(reader), selected);
    assert_eq!(send(&mut overlay, frame, Command::Back), Change::Closed);
    assert_eq!(reader.page_range(), page);
    (rows, height)
}

#[test]
fn applied_size_changes_definition_ink_and_paging_with_stable_ui_faces() {
    for (width, height, format, face, ui, size, larger) in [
        (480, 800, PixelFormat::Mono1, FONT, FONT, 24, 48),
        (800, 480, PixelFormat::Mono1, SANS, FONT, 24, 48),
        (1236, 1648, PixelFormat::Gray8, SANS, FONT, 42, 72),
        (1236, 1648, PixelFormat::Mono1, FONT, FONT, 42, 72),
        (1264, 1680, PixelFormat::Gray8, SANS, FONT, 44, 74),
        (1264, 1680, PixelFormat::Mono1, FONT, SANS, 44, 74),
    ] {
        let mut frame = Frame::with_format(width, height, format, usize::MAX).unwrap();
        let buffer = frame.pixels().as_ptr();
        let text = format!("À — “{WORD},” anyone?");
        let reader = TextReader::new(text.as_str(), face, &frame, TextStyle::new(size)).unwrap();
        let mut screen = ReaderScreen::new(reader, face, size);
        let anchor = ReadingPosition {
            chapter: None,
            byte_offset: (text.find(WORD).unwrap() + 2) as u64,
        };
        assert_eq!(screen.restore(anchor), Ok(true));
        let (rows, ink) = page_definition(screen.reader(), &mut frame, ui);
        assert_eq!(screen.anchor(), anchor);
        assert_eq!(screen.handle(Command::Menu, &frame), Ok(Change::Opened));
        for _ in size..larger {
            assert_eq!(screen.handle(Command::Right, &frame), Ok(Change::Redraw));
        }
        assert_eq!(screen.handle(Command::Select, &frame), Ok(Change::Reflow));
        assert_eq!(screen.reader().font_size(), larger);
        let (large_rows, large_ink) = page_definition(screen.reader(), &mut frame, ui);
        assert!(large_rows < rows && large_ink > ink);
        assert_eq!(screen.anchor(), anchor);
        assert_eq!(frame.pixels().as_ptr(), buffer);
    }
}

#[test]
fn large_type_and_maximum_definition_use_bounded_additional_heap() {
    for (width, height, format, ui) in [
        (800, 480, PixelFormat::Mono1, FONT),
        (1236, 1648, PixelFormat::Gray8, SANS),
    ] {
        let mut frame = Frame::with_format(width, height, format, usize::MAX).unwrap();
        let reader = TextReader::new(WORD, SANS, &frame, TextStyle::new(96)).unwrap();
        // Exclude the existing reader, frame and static fonts. Include the
        // owned 8 KiB result and glyph rasterization across repeated lookups.
        let mut overlay = DictionaryOverlay::default();
        overlay.open(&reader);
        let measured = allocation_counter::measure(|| {
            for _ in 0..3 {
                for command in [Command::Select, Command::Down, Command::Select] {
                    assert_eq!(
                        overlay
                            .command(command, &reader, &frame, ui, |_| Ok(Some("W".repeat(8192)))),
                        Some(Change::Redraw)
                    );
                    assert!(overlay.draw(&reader, &mut frame, ui).unwrap());
                }
            }
        });
        // The selection stays live. No definition should remain allocated.
        assert_eq!(overlay.selected_word(&reader), Some(WORD));
        println!(
            "{width} × {height} definition peak {} bytes",
            measured.bytes_max
        );
        assert_eq!(measured.bytes_current, 0);
        assert!(measured.bytes_max <= 48 * 1024);
    }
}
