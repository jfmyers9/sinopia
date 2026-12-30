//! Mounted X4 App, two books and a file-backed dictionary on a disposable host card.
//! Exit the first process mid-validation so neither Drop nor a close event can run.
#![cfg(feature = "sdcard")]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

#[path = "x4_offline_dictionary/daily.rs"]
mod daily;

use sinopia_core::{
    Display, Frame, Input, controls::Command, dictionary::DictionaryOverlay, touch::Gesture,
};
use sinopia_esp32::{
    checksum,
    waveshare::Button,
    x4::{App, Event, SHELF_LABELS},
};
use sinopia_fonts::SERIF;
use sinopia_reader::Limits;
use sinopia_storage::record;
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
    process,
    time::SystemTime,
};

const INTERRUPT: &str = "SINOPIA_TEST_X4_INTERRUPT_LOOKUP";
const NEXT: Event = Event::Button(Button::Page(Input::Next));
const SELECT: Event = Event::Button(Button::Middle);
const BACK: Event = Event::Button(Button::HoldMiddle);
const GREEN: Event = Event::Touch(Gesture::Hold(110, 50));
const SECOND_ROW: Event = Event::Touch(Gesture::Tap(240, 448));
const CENTER_TAP: Event = Event::Touch(Gesture::Tap(240, 400));
const WORDS: usize = 65_537;
const DEFINITION: &str = "Green — the colour of the buoy in the harbour.";
const SINGLE_INFO: &str = "StarDict's dict ifo file\nversion=3.0.0\nbookname=Other\n\
    wordcount=1\nidxfilesize=14\nsametypesequence=m\n";

// Both CrossPoint search roots contain valid but unrelated definitions for
// the same word. Neither should become a Sinopia slot or a repair source.
fn crosspoint(root: &Path) -> io::Result<()> {
    fs::create_dir(root.join(".crosspoint"))?;
    fs::write(
        root.join(".crosspoint/settings.json"),
        br#"{"dictionary":"Marine","fontSize":2}"#,
    )?;
    for folder in [".dictionaries/Marine", "dictionaries/Garden"] {
        let dir = root.join(folder);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("dictionary.dict"), b"Other")?;
        fs::write(dir.join("dictionary.idx"), b"green\0\0\0\0\0\0\0\0\x05")?;
        fs::write(dir.join("dictionary.ifo"), SINGLE_INFO)?;
    }
    Ok(())
}

// Include names, timestamps and contents outside /Sinopia, plus the dictionary
// files inside it. Stream the large assets instead of retaining their bytes.
fn protected(root: &Path) -> io::Result<BTreeMap<PathBuf, (SystemTime, u64, u32)>> {
    let state = root.join("Sinopia");
    let mut paths = vec![root.to_owned()];
    let mut snapshot = BTreeMap::new();
    let mut buf = [0; 2048];
    while let Some(dir) = paths.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let name = entry.file_name();
            if dir == state && !name.to_string_lossy().starts_with("dictionary") {
                continue;
            }
            let path = entry.path();
            if path == state {
                paths.push(path);
                continue;
            }
            let info = entry.metadata()?;
            let mut hash = crc32fast::Hasher::new();
            if info.is_dir() {
                paths.push(path.clone());
            } else {
                assert!(info.is_file());
                let mut file = fs::File::open(&path)?;
                loop {
                    let n = file.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    hash.update(&buf[..n]);
                }
            }
            snapshot.insert(path, (info.modified()?, info.len(), hash.finalize()));
        }
    }
    Ok(snapshot)
}

// Stream unique records into slot 4. The target lies after 1,024 full
// batches, beyond 1 MiB in both files. Slot 1 is an incomplete installation.
fn install(state: &Path) -> io::Result<()> {
    fs::create_dir(state)?;
    fs::write(state.join("dictionary.ifo"), SINGLE_INFO)?;
    fs::write(state.join("dictionary.dict"), b"Local")?;
    let path = state.join("dictionary4");
    let mut index = BufWriter::new(fs::File::create(path.with_extension("idx"))?);
    let mut data = BufWriter::new(fs::File::create(path.with_extension("dict"))?);
    let mut offset = 0u32;
    for i in 0..WORDS {
        let (key, body) = if i == WORDS - 1 {
            ("green".to_owned(), DEFINITION.to_owned())
        } else {
            (
                format!("entry{i:05}"),
                format!("Glossary entry number {i}."),
            )
        };
        write!(index, "{key}\0")?;
        index.write_all(&offset.to_be_bytes())?;
        index.write_all(&(body.len() as u32).to_be_bytes())?;
        data.write_all(body.as_bytes())?;
        offset += body.len() as u32;
    }
    index.flush()?;
    data.flush()?;
    let len = index.get_ref().metadata()?.len();
    assert!(len > 1 << 20 && offset > 1 << 20);
    drop((index, data));
    fs::write(
        path.with_extension("ifo"),
        format!(
            "StarDict's dict ifo file\nversion=3.0.0\nbookname=Harbour\nwordcount={WORDS}\nidxfilesize={len}\nsametypesequence=m\n"
        ),
    )
}

#[derive(Default)]
struct Panel {
    updates: usize,
    crc: u32,
    reject: bool,
}

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(frame.pixels().len(), 48_000);
        if self.reject {
            return Err(io::Error::other("wake interrupted"));
        }
        self.updates += 1;
        self.crc = checksum(frame);
        Ok(())
    }
}

fn boot(root: &Path) -> (App<'_>, Panel) {
    let frame = Limits::embedded().frame(480, 800).unwrap();
    let mut app = App::open(root, frame).unwrap();
    let mut panel = Panel::default();
    app.start(&mut panel).unwrap();
    (app, panel)
}

fn step(app: &mut App<'_>, panel: &mut Panel, event: Event) {
    app.step(panel, event, &SHELF_LABELS).unwrap();
}

fn expected_source(overlay: &mut DictionaryOverlay, row: usize) {
    use sinopia_core::dictionary::SlotSelection;
    let SlotSelection::Choose(mut picker) = SlotSelection::probe(|i| matches!(i, 0 | 3)) else {
        unreachable!()
    };
    assert!(picker.focus_row(row));
    overlay.set_sources(picker);
}

fn choose(app: &mut App<'_>, panel: &mut Panel) {
    let before = panel.updates;
    step(app, panel, GREEN);
    assert!(app.session().tools().active());
    assert!(!app.session().tools().loading());
    assert_eq!(panel.updates, before + 1);
    // A tap goes straight to checking, with no intervening focus redraw.
    step(app, panel, SECOND_ROW);
    assert!(app.session().tools().loading());
    assert_eq!(panel.updates, before + 2);
}

fn pending(app: &mut App<'_>, panel: &mut Panel, count: usize) {
    let before = panel.updates;
    for _ in 0..count {
        step(app, panel, Event::Poll);
        assert!(app.session().tools().loading());
    }
    assert_eq!(panel.updates, before);
    assert_eq!(checksum(app.frame()), panel.crc);
}

// Compare the last acknowledged reading frame and complete totals between
// processes, including time settled by the initial Hidden event.
fn checkpoint(app: &App<'_>, page: u32) -> String {
    let session = app.session();
    assert_eq!(session.screen().size(), 25);
    assert_eq!(session.displayed(), Some(session.screen().anchor()));
    assert!(session.reader().page_text().starts_with("The Green Buoy"));
    format!(
        "saved {} {page} {:?} {:?}",
        session.reader().book_id(),
        session.displayed(),
        session.tools().totals()
    )
}

fn interrupt(root: &Path) -> ! {
    let (mut app, mut panel) = boot(root);
    let shelf = app.session().shelf().unwrap();
    assert_eq!(shelf.books().len(), 2);
    let second = shelf.books()[1].id.unwrap();
    assert_ne!(shelf.books()[0].id, Some(second));
    for event in [NEXT, SELECT] {
        step(&mut app, &mut panel, event);
    }
    assert_eq!(app.session().reader().book_id(), second);
    let mut turns = 0;
    for _ in 0..3 {
        if app.session().reader().chapter_index() == Some(1) {
            break;
        }
        step(&mut app, &mut panel, NEXT);
        turns += 1;
    }
    assert!(turns > 0);
    for event in [SELECT, NEXT, SELECT] {
        step(&mut app, &mut panel, event);
    }
    let page = panel.crc;
    choose(&mut app, &mut panel);
    let hidden = app.session().tools().totals();
    assert_eq!(hidden.turns, turns);
    assert_eq!(hidden.sessions, 1);
    pending(&mut app, &mut panel, 513);
    assert_eq!(app.session().tools().totals(), hidden);
    println!("{}", checkpoint(&app, page));
    process::exit(0);
}

#[test]
fn mounted_lookup_across_interruption_and_reboot() {
    if env::var_os(INTERRUPT).is_some() {
        let root = env::current_dir().unwrap();
        assert_eq!(
            root.parent().unwrap(),
            env::temp_dir().canonicalize().unwrap()
        );
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("sinopia-card-")
        );
        interrupt(&root);
    }
    let card = card::Card::new();
    let books = card.0.join("Books");
    fs::create_dir(&books).unwrap();
    let first = books.join("a.epub");
    fs::write(&first, card::EPUB).unwrap();
    card::another_epub(&first, &books.join("b.epub"));
    let state = card.0.join("Sinopia");
    install(&state).unwrap();
    crosspoint(&card.0).unwrap();
    let original = protected(&card.0).unwrap();
    let output = process::Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "mounted_lookup_across_interruption_and_reboot",
            "--nocapture",
        ])
        .current_dir(&card.0)
        .env(INTERRUPT, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert_eq!(protected(&card.0).unwrap(), original);
    let (mut app, mut panel) = boot(&card.0);
    let page = panel.crc;
    let pixels = app.frame().pixels().as_ptr();
    let trace = String::from_utf8(output.stdout).unwrap();
    let saved = trace
        .lines()
        .find(|line| line.starts_with("saved "))
        .unwrap();
    assert_eq!(checkpoint(&app, page), saved);
    assert!(!app.session().tools().active());
    let anchor = app.session().displayed().unwrap();
    let id = app.session().reader().book_id();
    let position = state.join(format!("{id}.position"));
    let history = state.join(format!("statistics/{id}.txt"));
    assert_eq!(
        fs::read_to_string(&position).unwrap(),
        record::encode(anchor)
    );
    let copies = |path: &Path| {
        [
            path.to_owned(),
            path.with_extension("bak"),
            path.with_extension("new"),
        ]
        .map(|p| {
            p.try_exists().unwrap().then(|| {
                (
                    p.metadata().unwrap().modified().unwrap(),
                    fs::read(p).unwrap(),
                )
            })
        })
    };
    let progress = copies(&position);
    let turns = app.session().tools().totals().turns;
    // Slot 1 lacks its own index, even though both other directories have
    // one with the same name. Check the actual recovery advice on the panel.
    let before = panel.updates;
    for event in [GREEN, CENTER_TAP, Event::Poll] {
        step(&mut app, &mut panel, event);
    }
    assert_eq!(panel.updates, before + 2);
    assert!(!app.session().tools().loading());
    let mut reference = Limits::embedded().frame(480, 800).unwrap();
    let mut message = DictionaryOverlay::default();
    expected_source(&mut message, 0);
    message.open_at(app.session().reader(), 110, 50);
    message.message_at_selection(
        "Missing .idx file. Add the matching uncompressed index next to the .ifo file.",
    );
    assert!(
        message
            .draw(app.session().reader(), &mut reference, SERIF)
            .unwrap()
    );
    assert!(app.frame().pixels() == reference.pixels());
    step(&mut app, &mut panel, CENTER_TAP);
    assert_eq!(panel.crc, page);
    assert_eq!(panel.updates, before + 3);

    // Cancel a live job, then require a whole new validation on the next visit.
    choose(&mut app, &mut panel);
    let before_cancel = app.session().tools().totals();
    let saved_history = copies(&history);
    pending(&mut app, &mut panel, 17);
    let checking_updates = panel.updates;
    step(&mut app, &mut panel, SECOND_ROW);
    step(&mut app, &mut panel, Event::Poll);
    assert_eq!(panel.updates, checking_updates + 1);
    assert!(!app.session().tools().active());
    assert_eq!(panel.crc, page);
    assert_eq!(app.session().displayed(), Some(anchor));
    assert_eq!(app.session().tools().totals(), before_cancel);
    assert_eq!(copies(&history), saved_history);
    assert_eq!(copies(&position), progress);
    assert_eq!(protected(&card.0).unwrap(), original);

    choose(&mut app, &mut panel);
    let hidden = app.session().tools().totals();
    let statistics = copies(&history);
    assert_eq!(hidden.turns, turns);
    // Sleep retains the checking screen. Neither queued input nor polls
    // advance validation until the panel accepts a wake repaint.
    pending(&mut app, &mut panel, 1);
    let checking = panel.crc;
    let before_sleep = panel.updates;
    step(&mut app, &mut panel, Event::Sleep);
    assert!(app.sleeping());
    step(&mut app, &mut panel, SECOND_ROW);
    pending(&mut app, &mut panel, WORDS.div_ceil(64));
    panel.reject = true;
    assert!(app.step(&mut panel, Event::Wake, &SHELF_LABELS).is_err());
    assert!(app.sleeping());
    step(&mut app, &mut panel, NEXT);
    pending(&mut app, &mut panel, 1);
    assert_eq!(panel.updates, before_sleep);
    assert_eq!(app.session().tools().totals(), hidden);
    assert_eq!(app.session().displayed(), Some(anchor));
    panel.reject = false;
    step(&mut app, &mut panel, Event::Wake);
    assert!(!app.sleeping());
    assert_eq!(panel.crc, checking);
    assert_eq!(panel.updates, before_sleep + 1);
    pending(&mut app, &mut panel, WORDS.div_ceil(64) - 2);
    let updates = panel.updates;
    step(&mut app, &mut panel, Event::Poll);
    assert_eq!(panel.updates, updates + 1);
    assert!(!app.session().tools().loading());

    // Independent button selection and known text verify the held word,
    // selected slot and final record without reusing filesystem lookup.
    let reader = app.session().reader();
    let mut overlay = DictionaryOverlay::default();
    expected_source(&mut overlay, 1);
    overlay.open(reader);
    overlay.command(Command::Down, reader, &reference, SERIF, |_| unreachable!());
    overlay.lookup_selected(reader, |word| {
        assert_eq!(word, "Green");
        Ok(Some(DEFINITION.to_owned()))
    });
    assert!(overlay.draw(reader, &mut reference, SERIF).unwrap());
    assert!(app.frame().pixels() == reference.pixels());
    assert_eq!(panel.crc, checksum(&reference));
    step(&mut app, &mut panel, CENTER_TAP);
    step(&mut app, &mut panel, Event::Poll);
    assert_eq!(panel.updates, before_sleep + 3);
    assert!(!app.session().tools().active());
    assert_eq!(panel.crc, page);
    assert_eq!(app.frame().pixels().as_ptr(), pixels);
    assert_eq!(app.session().displayed(), Some(anchor));
    assert_eq!(app.session().tools().totals(), hidden);
    assert_eq!(copies(&history), statistics);
    assert_eq!(copies(&position), progress);
    step(&mut app, &mut panel, BACK);
    assert!(app.session().library_open());
    // The brief return to reading before shelf entry may earn visible time.
    let settled = checkpoint(&app, page);
    assert_eq!(app.session().tools().totals().turns, turns);
    drop(app);
    let (app, panel) = boot(&card.0);
    assert_eq!(checkpoint(&app, panel.crc), settled);
    assert_eq!(copies(&position), progress);
    assert_eq!(protected(&card.0).unwrap(), original);
}
