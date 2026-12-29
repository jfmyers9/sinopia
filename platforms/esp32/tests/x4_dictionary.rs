//! Host-only X4 Pro portrait session, with real seekable files on a disposable card.
#![cfg(feature = "sdcard")]

#[allow(dead_code)] // Other card tests also need the EPUB rewriting helpers.
#[path = "support/card.rs"]
mod card;

#[path = "x4_dictionary/bench.rs"]
mod bench;
#[path = "x4_dictionary/home.rs"]
mod home;

use card::{Card, EPUB};
use sinopia_core::{
    Display, Frame, Input, PixelFormat,
    controls::{Change, Command, draw_list},
    dictionary::DictionaryOverlay,
    touch::Gesture::{self, Hold, Tap},
};
use sinopia_esp32::{
    checksum,
    sdcard::{Session, ShelfLabels},
    waveshare::{Button, render_screen},
    x4::{Event, daily, input::Contact},
};
use sinopia_fonts::SERIF;
use sinopia_reader::Limits;
use std::{fs, io, path::Path, time::SystemTime};

const GREEN: Gesture = Hold(110, 50);
const THE: Gesture = Hold(52, 50);
const BODY: &str = "The colour of the buoy.";
const PADDING_BYTES: usize = 224;

// Long sorted keys followed by the target. Neither the index nor one
// 64-record batch fits in the 2 KiB read buffer.
fn install(card: &Card, count: usize, body: &str) {
    let state = card.0.join("Sinopia");
    fs::create_dir_all(&state).unwrap();
    let mut index = Vec::new();
    let mut record = |key: &str| {
        index.extend_from_slice(key.as_bytes());
        index.push(0);
        index.extend(0u32.to_be_bytes());
        index.extend((body.len() as u32).to_be_bytes());
    };
    for i in 0..count - 1 {
        record(&format!("a{i:0214}"));
    }
    record("green");
    assert_eq!(index.len(), (count - 1) * PADDING_BYTES + 14);
    let info = format!(
        "StarDict's dict ifo file\nversion=3.0.0\nbookname=Buoys\nwordcount={count}\nidxfilesize={}\nsametypesequence=m\n",
        index.len()
    );
    fs::write(state.join("dictionary.idx"), index).unwrap();
    fs::write(state.join("dictionary.dict"), body).unwrap();
    fs::write(state.join("dictionary.ifo"), info).unwrap();
}

#[derive(Default)]
struct Panel {
    accepted: usize,
    last: u32,
    reject: bool,
}

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!((frame.width(), frame.height()), (480, 800));
        assert_eq!(frame.format(), PixelFormat::Mono1);
        assert_eq!(frame.pixels().len(), 48_000);
        if self.reject {
            return Err(io::Error::other("panel interrupted"));
        }
        self.accepted += 1;
        self.last = checksum(frame);
        Ok(())
    }
}

// Include FAT rotation and timestamps to detect rewrites of identical bytes.
fn copies(path: &Path) -> [Option<(SystemTime, Vec<u8>)>; 3] {
    assert!(path.is_file());
    [
        path.to_owned(),
        path.with_extension("bak"),
        path.with_extension("new"),
    ]
    .map(|file| {
        file.try_exists().unwrap().then(|| {
            (
                file.metadata().unwrap().modified().unwrap(),
                fs::read(file).unwrap(),
            )
        })
    })
}

struct Reader<'a> {
    session: Session<'a>,
    frame: Frame,
    panel: Panel,
}

impl<'a> Reader<'a> {
    fn boot(card: &'a Card) -> Self {
        let mut frame = Limits::embedded().frame(480, 800).unwrap();
        let mut panel = Panel::default();
        let mut session = card.open(&frame);
        assert_eq!(session.path(), Some(card.0.join("book.epub").as_path()));
        render_screen(session.screen(), &mut frame).unwrap();
        panel.present(&frame).unwrap();
        session.presented();
        Self {
            session,
            frame,
            panel,
        }
    }

    fn touch(&mut self, gesture: Gesture) -> Change {
        self.session
            .touch(
                &mut self.frame,
                &mut self.panel,
                gesture,
                &ShelfLabels::BUTTONS,
            )
            .unwrap()
    }

    fn poll(&mut self) -> Change {
        self.session
            .poll_tools(&mut self.frame, &mut self.panel)
            .unwrap()
    }

    fn pending(&mut self) {
        let before = self.panel.accepted;
        assert!(self.session.tools().loading());
        assert_eq!(self.poll(), Change::None);
        assert!(self.session.tools().loading());
        assert_eq!(self.panel.accepted, before);
        assert_eq!(checksum(&self.frame), self.panel.last);
    }

    fn finish(&mut self, expected: DictionaryOverlay) {
        let before = self.panel.accepted;
        assert_eq!(self.poll(), Change::Redraw);
        assert_eq!(self.panel.accepted, before + 1);
        self.check_and_dismiss(expected);
    }

    fn check_and_dismiss(&mut self, expected: DictionaryOverlay) {
        assert!(!self.session.tools().loading());
        let before = self.panel.accepted;
        assert_eq!(self.poll(), Change::None);
        assert_eq!(self.panel.accepted, before);
        let mut reference = Limits::embedded().frame(480, 800).unwrap();
        assert!(
            expected
                .draw(self.session.reader(), &mut reference, SERIF)
                .unwrap()
        );
        assert!(
            self.frame.pixels() == reference.pixels(),
            "unexpected overlay"
        );
        assert_eq!(self.panel.last, checksum(&reference));
        // Right edge is normally Next. Here it must only dismiss.
        assert_eq!(self.touch(Tap(479, 400)), Change::Closed);
        assert_eq!(self.panel.accepted, before + 1);
    }

    fn lookup(&mut self, batches: usize) {
        self.lookup_body(batches, BODY);
    }

    fn lookup_body(&mut self, batches: usize, body: &str) {
        for _ in 1..batches {
            self.pending();
        }
        // Derive the expected second word by button navigation, bypassing
        // touch hit-testing, the file lookup and lowercase fallback.
        let reader = self.session.reader();
        let mut expected = DictionaryOverlay::default();
        expected.open(reader);
        expected.command(
            Command::Down,
            reader,
            &self.frame,
            SERIF,
            |_| unreachable!(),
        );
        expected.lookup_selected(reader, |word| {
            assert_eq!(word, "Green");
            Ok(Some(body.into()))
        });
        if batches == 1 {
            self.check_and_dismiss(expected);
        } else {
            self.finish(expected);
        }
    }
}

fn start(card: &Card) -> Reader<'_> {
    fs::write(card.0.join("book.epub"), EPUB).unwrap();
    install(card, 129, BODY);
    let mut reader = Reader::boot(card);
    // Earn a real turn and durable position away from the book's first page.
    for _ in 0..3 {
        if reader.session.reader().chapter_index() == Some(1) {
            break;
        }
        assert_eq!(
            reader
                .session
                .press(
                    &mut reader.frame,
                    &mut reader.panel,
                    Button::Page(Input::Next)
                )
                .unwrap(),
            Change::Turned
        );
    }
    assert!(
        reader
            .session
            .reader()
            .page_text()
            .starts_with("The Green Buoy")
    );
    assert!(reader.session.tools().totals().turns > 0);
    reader
}

fn visit(reader: &mut Reader<'_>, gesture: Gesture, action: impl FnOnce(&mut Reader<'_>)) {
    let state = reader
        .session
        .path()
        .unwrap()
        .parent()
        .unwrap()
        .join("Sinopia");
    let id = reader.session.reader().book_id();
    let progress = state.join(format!("{id}.position"));
    let stats = state.join(format!("statistics/{id}.txt"));
    let saved = copies(&progress);
    let anchor = reader.session.screen().anchor();
    let pixels = reader.frame.pixels().as_ptr();
    let page = reader.panel.last;
    let turns = reader.session.tools().totals().turns;
    let before = reader.panel.accepted;
    assert_eq!(reader.touch(gesture), Change::Opened);
    assert_eq!(reader.panel.accepted, before + 1);
    assert_ne!(reader.panel.last, page);
    // Hidden may legitimately checkpoint the preceding visible interval.
    let hidden = reader.session.tools().totals();
    assert_eq!(hidden.turns, turns);
    let history = copies(&stats);
    action(reader);
    assert!(!reader.session.tools().active());
    let updates = reader.panel.accepted;
    assert_eq!(reader.poll(), Change::None);
    assert_eq!(reader.panel.accepted, updates);
    assert_eq!(reader.panel.last, page);
    assert_eq!(checksum(&reader.frame), page);
    assert_eq!(reader.frame.pixels().as_ptr(), pixels);
    assert_eq!(reader.session.screen().anchor(), anchor);
    assert_eq!(reader.session.tools().totals(), hidden);
    assert_eq!(copies(&progress), saved);
    assert_eq!(copies(&stats), history);
}

#[test]
fn single_batch_touch_needs_only_the_definition_and_return_frames() {
    let card = Card::new();
    let mut reader = start(&card);
    for words in [1, 64, 65] {
        install(&card, words, BODY);
        let before = reader.panel.accepted;
        visit(&mut reader, GREEN, |reader| {
            reader.lookup(words.div_ceil(64))
        });
        // The 65th record requires a cancellable checking panel.
        assert_eq!(
            reader.panel.accepted - before,
            if words <= 64 { 2 } else { 3 }
        );
    }
}

struct Host;

impl daily::Host for Host {
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }

    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}

fn daily_step(reader: &mut daily::Reader<'_>, panel: &mut Panel, event: Event, redraws: usize) {
    let before = panel.accepted;
    assert!(
        !reader
            .step(panel, daily::Input::Reader(event), &mut Host)
            .unwrap()
    );
    assert_eq!(panel.accepted, before + redraws, "{event:?}");
    if reader.selecting() {
        assert_ne!(panel.last, checksum(reader.app().frame()));
    } else {
        assert_eq!(panel.last, checksum(reader.app().frame()));
    }
}

#[test]
fn daily_cancel_then_turn_immediately_and_resume_the_acknowledged_page() {
    use Event::{Button as Key, Poll, Touch};
    let card = Card::new();
    // Seed an acknowledged passage without depending on the startup menu.
    let books = card.0.join("Books");
    fs::create_dir(&books).unwrap();
    let book = books.join("clock.epub");
    fs::write(&book, EPUB).unwrap();
    install(&card, 129, BODY);
    let mut panel = Panel::default();
    let next = Button::Page(Input::Next);
    let (id, green) = {
        let mut frame = Limits::embedded().frame(480, 800).unwrap();
        let mut session = Session::open_book(&card.0, &book, &frame).unwrap();
        render_screen(session.screen(), &mut frame).unwrap();
        panel.present(&frame).unwrap();
        session.presented();
        assert_eq!(
            session.press(&mut frame, &mut panel, next).unwrap(),
            Change::Turned
        );
        assert!(session.reader().page_text().starts_with("The Green Buoy"));
        (session.reader().book_id(), session.displayed().unwrap())
    };
    let state = card.0.join("Sinopia");
    let progress = state.join(format!("{id}.position"));
    let stats = state.join(format!("statistics/{id}.txt"));
    let boot = |panel: &mut Panel| {
        let mut reader = daily::Reader::open(&card.0, &mut Host).unwrap();
        reader.start(panel).unwrap();
        assert_eq!(reader.app().session().path(), Some(book.as_path()));
        assert!(!reader.app().session().tools().active());
        reader
    };
    let mut reader = boot(&mut panel);
    assert_eq!(reader.app().session().displayed(), Some(green));
    assert!(
        reader
            .app()
            .session()
            .reader()
            .page_text()
            .starts_with("The Green Buoy")
    );
    let page = panel.last;
    let mut contact = Contact::default();
    let mut ms = 0;
    let mut point = |x: u16, y: u16, duration| {
        let [xl, xh] = x.to_le_bytes();
        let [yl, yh] = y.to_le_bytes();
        ms += 10;
        assert_eq!(
            contact.report(&[0x81, 0, xl, xh, yl, yh, 1, 0, 0], ms),
            None
        );
        ms += duration;
        contact.report(&[0x80], ms).unwrap()
    };
    // A hold in the previous-page zone must select the second word.
    let held = point(110, 50, 500);
    assert_eq!(held, Touch(GREEN));
    let saved = copies(&progress);
    let turns = reader.app().session().tools().totals().turns;
    daily_step(&mut reader, &mut panel, held, 1);
    daily_step(&mut reader, &mut panel, point(75, 120, 80), 1);
    assert!(reader.loading());
    let history = copies(&stats);
    let hidden = reader.app().session().tools().totals();
    assert_eq!(hidden.turns, turns);
    let mut reference = Limits::embedded().frame(480, 800).unwrap();
    let mut overlay = DictionaryOverlay::default();
    overlay.enable_highlights();
    let text = reader.app().session().reader();
    overlay.open(text);
    overlay.command(Command::Down, text, &reference, SERIF, |_| unreachable!());
    assert_eq!(overlay.selected_word(text), Some("Green"));
    overlay.draw(text, &mut reference, SERIF).unwrap();
    draw_list(
        &mut reference,
        SERIF,
        "Green",
        &["Checking word index…", "Cancel lookup (Back)"],
        1,
    )
    .unwrap();
    assert!(reader.app().frame().pixels() == reference.pixels());
    daily_step(&mut reader, &mut panel, Poll, 0);
    daily_step(&mut reader, &mut panel, point(240, 448, 80), 1);
    assert!(!reader.loading());
    assert_eq!(panel.last, page);
    assert_eq!(reader.app().session().displayed(), Some(green));
    assert_eq!(reader.app().session().tools().totals(), hidden);
    assert_eq!(copies(&progress), saved);
    assert_eq!(copies(&stats), history);

    // No idle poll between cancel and the first fresh page press.
    daily_step(&mut reader, &mut panel, Key(next), 1);
    let following = reader.app().session().displayed().unwrap();
    assert_ne!(following, green);
    assert_eq!(reader.app().session().tools().totals().turns, turns + 1);
    let following_page = panel.last;
    daily_step(&mut reader, &mut panel, Poll, 0);
    assert!(
        reader
            .step(&mut panel, daily::Input::Sleep, &mut Host)
            .unwrap()
    );
    drop(reader);
    let mut reader = boot(&mut panel);
    assert_eq!(panel.last, following_page);
    assert_eq!(reader.app().session().displayed(), Some(following));
    assert_eq!(reader.app().session().tools().totals().turns, turns + 1);

    // A fresh hold validates all three batches. The center tap belongs
    // to the definition, even though it normally opens the daily menu.
    daily_step(&mut reader, &mut panel, point(10, 400, 70), 1);
    assert_eq!(panel.last, page);
    daily_step(&mut reader, &mut panel, point(110, 50, 620), 1);
    daily_step(&mut reader, &mut panel, point(75, 120, 80), 1);
    for updates in [0, 0, 1] {
        daily_step(&mut reader, &mut panel, Poll, updates);
    }
    let text = reader.app().session().reader();
    overlay.lookup_selected(text, |word| {
        assert_eq!(word, "Green");
        Ok(Some(BODY.into()))
    });
    overlay.draw(text, &mut reference, SERIF).unwrap();
    assert!(reader.app().frame().pixels() == reference.pixels());
    daily_step(&mut reader, &mut panel, point(240, 400, 80), 1);
    assert_eq!(panel.last, page);
    daily_step(&mut reader, &mut panel, point(470, 400, 80), 1);
    assert_eq!(panel.last, following_page);
    assert_eq!(reader.app().session().displayed(), Some(following));
    assert_eq!(reader.app().session().tools().totals().turns, turns + 3);

    // The second lookup uses only the definition and return frames.
    daily_step(&mut reader, &mut panel, point(10, 400, 70), 1);
    daily_step(&mut reader, &mut panel, point(110, 50, 600), 1);
    daily_step(&mut reader, &mut panel, point(75, 120, 80), 1);
    assert!(!reader.loading());
    assert!(reader.app().frame().pixels() == reference.pixels());
    daily_step(&mut reader, &mut panel, point(240, 400, 80), 1);
    // A changed source must invalidate both warm and saved checkpoints.
    install(&card, 130, BODY);
    // Deep sleep during a later lookup drops the job. Reopening must
    // restore the passage directly, with no stale definition on a poll.
    daily_step(&mut reader, &mut panel, point(110, 50, 600), 1);
    daily_step(&mut reader, &mut panel, point(75, 120, 80), 1);
    daily_step(&mut reader, &mut panel, Poll, 0);
    assert!(reader.loading());
    let saved = copies(&progress);
    assert!(
        reader
            .step(&mut panel, daily::Input::Sleep, &mut Host)
            .unwrap()
    );
    drop(reader);
    let mut reader = boot(&mut panel);
    daily_step(&mut reader, &mut panel, Poll, 0);
    assert_eq!(panel.last, page);
    assert_eq!(reader.app().session().displayed(), Some(green));
    assert_eq!(reader.app().session().tools().totals().turns, turns + 4);
    assert_eq!(copies(&progress), saved);
}

#[test]
fn cancel_between_batches_then_lookup_another_word_and_reopen() {
    let card = Card::new();
    let mut reader = start(&card);
    visit(&mut reader, THE, |reader| {
        reader.pending();
        assert_eq!(reader.touch(Tap(479, 400)), Change::None);
        assert_eq!(reader.touch(Tap(240, 448)), Change::Closed);
    });
    visit(&mut reader, GREEN, |reader| reader.lookup(3));
    // A new visit must reopen the files. Removing one record takes the
    // index exactly down to two 64-record polls.
    install(&card, 128, BODY);
    visit(&mut reader, GREEN, |reader| reader.lookup(2));
}

#[test]
fn lost_index_during_validation_reports_storage_error_and_repair_retries() {
    let card = Card::new();
    let mut reader = start(&card);
    visit(&mut reader, GREEN, |reader| {
        reader.pending();
        // Lose the unread tail of the already-open index. An eager loader
        // would have cached it and miss this fault in the second batch.
        fs::OpenOptions::new()
            .write(true)
            .open(card.0.join("Sinopia/dictionary.idx"))
            .unwrap()
            .set_len((64 * PADDING_BYTES) as u64)
            .unwrap();
        let mut message = DictionaryOverlay::default();
        message.open_at(reader.session.reader(), 110, 50);
        message.message_at_selection("Cannot read the dictionary. Check storage and try again.");
        reader.finish(message);
    });
    install(&card, 129, BODY);
    visit(&mut reader, GREEN, |reader| reader.lookup(3));
}

#[test]
fn rejected_definition_preserves_the_last_acknowledged_passage_on_restart() {
    let card = Card::new();
    let mut reader = start(&card);
    let anchor = reader.session.screen().anchor();
    let page = reader.panel.last;
    let id = reader.session.reader().book_id();
    let progress = card.0.join(format!("Sinopia/{id}.position"));
    let stats = card.0.join(format!("Sinopia/statistics/{id}.txt"));
    let saved = copies(&progress);
    assert_eq!(reader.touch(GREEN), Change::Opened);
    let hidden = reader.session.tools().totals();
    let history = copies(&stats);
    reader.pending();
    reader.pending();
    let accepted = (reader.panel.accepted, reader.panel.last);
    reader.panel.reject = true;
    let error = reader
        .session
        .poll_tools(&mut reader.frame, &mut reader.panel)
        .unwrap_err();
    assert_eq!(error.to_string(), "panel interrupted");
    assert_eq!((reader.panel.accepted, reader.panel.last), accepted);
    assert_ne!(checksum(&reader.frame), reader.panel.last);
    assert_eq!(reader.session.tools().totals(), hidden);
    drop(reader);
    assert_eq!(copies(&progress), saved);
    assert_eq!(copies(&stats), history);

    let mut retry = Reader::boot(&card);
    assert_eq!(retry.session.screen().anchor(), anchor);
    assert_eq!(retry.panel.last, page);
    assert_eq!(retry.session.tools().totals(), hidden);
    assert!(!retry.session.tools().active());
    // Index validation finished before presentation failed. Reuse only the index.
    visit(&mut retry, GREEN, |reader| reader.lookup(1));
}

#[test]
fn interrupted_validation_and_replacement_survive_cold_restarts() {
    let card = Card::new();
    let state = card.0.join("Sinopia");
    let mut reader = start(&card);
    let id = reader.session.reader().book_id();
    let position = state.join(format!("{id}.position"));
    let stats = state.join(format!("statistics/{id}.txt"));
    let saved = copies(&position);
    let page = reader.panel.last;
    let anchor = reader.session.screen().anchor();
    let turns = reader.session.tools().totals().turns;
    let assets = || {
        let mut files = fs::read_dir(&state)
            .unwrap()
            .map(Result::unwrap)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("dictionary")
            })
            .map(|entry| {
                (
                    entry.file_name(),
                    entry.metadata().unwrap().modified().unwrap(),
                    fs::read(entry.path()).unwrap(),
                )
            })
            .collect::<Vec<_>>();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        files
    };

    // Interrupt a real, partially validated set while reading is hidden.
    let original = assets();
    assert_eq!(reader.touch(GREEN), Change::Opened);
    reader.pending();
    let hidden = copies(&stats);
    drop(reader);
    assert_eq!(copies(&stats), hidden);
    assert_eq!(copies(&position), saved);
    assert_eq!(assets(), original);

    let restart = || {
        let reader = Reader::boot(&card);
        assert_eq!(reader.session.screen().anchor(), anchor);
        assert_eq!(reader.panel.last, page);
        assert_eq!(reader.session.tools().totals().turns, turns);
        assert!(!reader.session.tools().active());
        reader
    };
    let info = state.join("dictionary.ifo");
    let staging = state.join("dictionary.part");
    let index = state.join("dictionary.idx");
    // The installer publishes .ifo last. Neither a staged marker nor
    // orphaned index and data files should be treated as a ready set.
    fs::rename(&info, &staging).unwrap();
    let partial = assets();
    let mut reader = restart();
    visit(&mut reader, GREEN, |reader| {
        let mut message = DictionaryOverlay::default();
        message.open_at(reader.session.reader(), 110, 50);
        message.message_at_selection(
            "No dictionary installed.\n\nCopy a StarDict folder to /Sinopia/Dictionaries.",
        );
        reader.check_and_dismiss(message);
    });
    drop(reader);
    assert_eq!(assets(), partial);

    // Keep the declared length intact but damage the last key. The new
    // session must validate all three batches before allowing lookup.
    let mut bytes = fs::read(&index).unwrap();
    bytes[128 * PADDING_BYTES] = 0xff;
    fs::write(&index, bytes).unwrap();
    fs::rename(&staging, &info).unwrap();
    let damaged = assets();
    let mut reader = restart();
    visit(&mut reader, GREEN, |reader| {
        reader.pending();
        reader.pending();
        let mut message = DictionaryOverlay::default();
        message.open_at(reader.session.reader(), 110, 50);
        message.message_at_selection(
            "Invalid dictionary. Replace the three files with a matching StarDict set.",
        );
        reader.finish(message);
    });
    drop(reader);
    assert_eq!(assets(), damaged);

    // Replace the same slot with a shorter index and a different definition.
    fs::remove_file(info).unwrap();
    let replacement = "A freshly painted buoy.";
    install(&card, 65, replacement);
    let repaired = assets();
    let mut reader = restart();
    visit(&mut reader, GREEN, |reader| {
        reader.lookup_body(2, replacement)
    });
    drop(reader);
    assert_eq!(assets(), repaired);
    assert_eq!(copies(&position), saved);
}

#[test]
fn named_html_with_synonym_reopens_directly_and_keeps_the_page() {
    let card = Card::new();
    let mut reader = start(&card);
    let state = card.0.join("Sinopia");
    let named = state.join("Dictionaries/Marine");
    fs::create_dir_all(&named).unwrap();
    let body = "<p>The colour &amp; the buoy.</p>";
    install(&card, 65, body);
    // Use only the synonym for the selected word.
    let info = fs::read_to_string(state.join("dictionary.ifo")).unwrap();
    fs::write(
        state.join("dictionary.ifo"),
        info.replace("sequence=m", "sequence=h\nsynwordcount=1"),
    )
    .unwrap();
    let mut idx = fs::read(state.join("dictionary.idx")).unwrap();
    idx[64 * PADDING_BYTES..64 * PADDING_BYTES + 5].copy_from_slice(b"water");
    fs::write(state.join("dictionary.idx"), idx).unwrap();
    for ext in ["ifo", "idx", "dict"] {
        fs::rename(
            state.join(format!("dictionary.{ext}")),
            named.join(format!("words.{ext}")),
        )
        .unwrap();
    }
    fs::write(named.join("words.syn"), b"green\0\0\0\0\x40").unwrap();
    let expected = "The colour & the buoy.";
    assert_eq!(reader.session.tools().dictionary_count().unwrap(), 1);
    visit(&mut reader, GREEN, |reader| reader.lookup_body(2, expected));
    visit(&mut reader, GREEN, |reader| reader.lookup_body(1, expected));
    drop(reader);
    let mut reader = Reader::boot(&card);
    visit(&mut reader, GREEN, |reader| reader.lookup_body(1, expected));
}
