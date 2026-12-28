//! Start at the offline handoff from a catalog import. The adapter is
//! stopped during review, and only a fresh adapter sees the new save.
use sinopia_core::{
    BookId, Display, Frame, Input, PixelFormat, ProgressStore, Publication, ReadingPosition,
    TextReader, TextStyle, View,
    controls::{
        Change,
        Command::{self, Back, Down, Right, Select, Up},
    },
    dictionary::{DictionaryOverlay, SlotSelection},
};
use sinopia_esp32::{
    checksum,
    sdcard::Session,
    waveshare::{Button, render_screen},
};
use sinopia_kindle::{PW5, Profile, filesystem::Library};
use sinopia_reader::Limits;
use sinopia_storage::FileProgressStore;
use std::{
    collections::BTreeMap,
    convert::Infallible,
    fs,
    path::{Path, PathBuf},
};

const EPUB: &[u8] = include_bytes!("../../../examples/the-tide-clock.epub");
const IMPORT: &str = "Books/Clock from catalog.epub";
const FONT: &[u8] = sinopia_fonts::SERIF;
const LOCAL: ReadingPosition = ReadingPosition {
    chapter: Some(1),
    byte_offset: 0,
};
// Inside the heading, deliberately distinct from the start of its page.
const REVIEWED: ReadingPosition = ReadingPosition {
    chapter: Some(2),
    byte_offset: 4,
};

fn install(state: &Path, stem: &str, entries: &[(&str, &str)]) {
    let mut index = Vec::new();
    let mut data = Vec::new();
    for (word, body) in entries {
        index.extend(word.as_bytes());
        index.push(0);
        index.extend((data.len() as u32).to_be_bytes());
        index.extend((body.len() as u32).to_be_bytes());
        data.extend_from_slice(body.as_bytes());
    }
    let info = format!(
        "StarDict's dict ifo file\nversion=3.0.0\nbookname=Local\nwordcount={}\nidxfilesize={}\nsametypesequence=m\n",
        entries.len(),
        index.len()
    );
    let base = state.join(stem);
    fs::write(base.with_extension("ifo"), info).unwrap();
    fs::write(base.with_extension("idx"), index).unwrap();
    fs::write(base.with_extension("dict"), data).unwrap();
}

fn assets(state: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(state)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("dictionary")
        })
        .map(|entry| (entry.path(), fs::read(entry.path()).unwrap()))
        .collect()
}

#[derive(Default)]
struct Panel(Vec<u32>);

impl Display for Panel {
    type Error = Infallible;

    fn present(&mut self, frame: &Frame) -> Result<(), Infallible> {
        self.0.push(checksum(frame));
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Device {
    Sd,
    Kindle,
}

impl Device {
    fn settings(self) -> (Profile, Limits) {
        match self {
            Self::Sd => (
                Profile {
                    width: 480,
                    height: 800,
                    font_size: 24,
                },
                Limits::embedded(),
            ),
            Self::Kindle => (
                PW5,
                Limits {
                    format: PixelFormat::Gray8,
                    frame_bytes: usize::from(PW5.width) * usize::from(PW5.height),
                    ..Limits::embedded()
                },
            ),
        }
    }

    fn store(self, state: &Path) -> FileProgressStore {
        match self {
            Self::Sd => FileProgressStore::on_fat(state),
            Self::Kindle => FileProgressStore::new(state),
        }
    }

    fn run(self, root: &Path, keys: &[Command], expected: ReadingPosition) -> Vec<u32> {
        let mut panel = Panel::default();
        let (profile, limits) = self.settings();
        match self {
            Self::Sd => {
                let mut frame = limits.frame(profile.width, profile.height).unwrap();
                let mut session = Session::open(Some(root), &frame, |_| {}).unwrap();
                // The built-in flash fallback contains the very same EPUB.
                assert_eq!(session.path().unwrap(), root.join(IMPORT));
                render_screen(session.screen(), &mut frame).unwrap();
                panel.present(&frame).unwrap();
                session.presented();
                for &key in keys {
                    let button = match key {
                        Up => Button::Tools,
                        Right | Down => Button::Page(Input::Next),
                        Select => Button::Middle,
                        Back => Button::HoldMiddle,
                        _ => unreachable!(),
                    };
                    session.press(&mut frame, &mut panel, button).unwrap();
                    if session.tools().loading() {
                        // Each tiny index completes (or fails) in one batch.
                        assert_eq!(
                            session.poll_tools(&mut frame, &mut panel).unwrap(),
                            Change::Redraw
                        );
                        assert!(!session.tools().loading());
                    }
                }
                assert!(!session.tools().active());
                assert_eq!(session.screen().anchor(), expected);
                assert_eq!(session.tools().totals().turns, 1);
            }
            Self::Kindle => {
                let mut library =
                    Library::open(&root.join("Books"), &root.join("Sinopia")).unwrap();
                assert_eq!(
                    library.shelf().selected().unwrap().locations,
                    [root.join(IMPORT)]
                );
                let commands = std::iter::once(Select).chain(keys.iter().copied());
                assert_eq!(
                    library
                        .run(profile, FONT, &limits, &mut panel, commands)
                        .unwrap(),
                    Some(expected)
                );
                panel.0.remove(0); // Initial shelf.
            }
        }
        panel.0
    }
}

// Render from the known chapter and literal definitions, without consulting
// the adapter, progress, lookup code or any of the dictionary files.
fn check_visit(device: Device, frames: &[u32]) -> u32 {
    let (profile, limits) = device.settings();
    let mut frame = limits.frame(profile.width, profile.height).unwrap();
    let book = Publication::with_limits(EPUB, limits.epub).unwrap();
    let reader = TextReader::from_publication(
        book.into(),
        2,
        FONT,
        &frame,
        TextStyle::new(profile.font_size),
    )
    .unwrap();
    assert_eq!(reader.page_range().start, 0);
    assert!(
        reader
            .page_text()
            .starts_with("The Other Key\n\nHer father opened")
    );
    reader.render(&mut frame);
    let page = checksum(&frame);
    let mut overlay = DictionaryOverlay::default();
    assert_eq!(overlay.open(&reader), Change::Opened);
    assert_eq!(overlay.selected_word(&reader), Some("The"));
    overlay.draw(&reader, &mut frame, FONT).unwrap();
    let the = checksum(&frame);
    // All three slots have metadata, including the damaged second source.
    let SlotSelection::Choose(mut picker) = SlotSelection::probe(|i| i < 3) else {
        unreachable!()
    };
    let mut show = |slot, key, word: &str, body: Option<&str>| {
        assert!(picker.focus_row(slot));
        overlay.set_sources(picker);
        assert_eq!(
            overlay.command(key, &reader, &frame, FONT, |query| {
                assert_eq!(query, word);
                Ok(Some(body.unwrap().to_owned()))
            }),
            Some(Change::Redraw)
        );
        assert_eq!(overlay.selected_word(&reader), Some(word));
        assert!(overlay.draw(&reader, &mut frame, FONT).unwrap());
        checksum(&frame)
    };
    let other = show(0, Down, "Other", None);
    let first = show(0, Select, "Other", Some("Different."));
    assert_eq!(show(0, Select, "Other", None), other);
    let key = show(0, Down, "Key", None);
    let second = show(0, Select, "Key", Some("Opens a lock."));
    assert_eq!(show(0, Select, "Key", None), key);
    let alternate = show(2, Select, "Key", Some("A musical scale."));
    assert_ne!(other, first);
    assert_ne!(key, second);
    assert_ne!(second, alternate);

    let mut damaged = DictionaryOverlay::default();
    damaged.message("Invalid dictionary. Replace the three files with a matching StarDict set.");
    assert!(damaged.draw(&reader, &mut frame, FONT).unwrap());

    let error = checksum(&frame);
    assert_ne!(error, page);

    // Each visit presents the tools menu, the dictionary row, the chooser,
    // one frame per slot movement and the loading message before lookup.
    assert_eq!(frames.len(), 30);
    assert_eq!(frames[0], page);
    let (primary, rest) = frames[1..].split_at(11);
    let (broken, third) = rest.split_at(7);
    assert_eq!(primary[4..], [the, other, first, other, key, second, page]);
    assert_eq!(broken[5..], [error, page]);
    assert_eq!(third[6..], [the, other, key, alternate, page]);
    page
}

fn exercise(device: Device) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let state = root.join("Sinopia");
    fs::create_dir(root.join("Books")).unwrap();
    fs::write(root.join(IMPORT), EPUB).unwrap();
    fs::create_dir(&state).unwrap();
    install(
        &state,
        "dictionary",
        &[("key", "Opens a lock."), ("other", "Different.")],
    );
    install(&state, "dictionary2", &[("key", "Damaged.")]);
    fs::write(state.join("dictionary2.idx"), b"truncated").unwrap();
    install(&state, "dictionary3", &[("key", "A musical scale.")]);
    let original = assets(&state);
    assert_eq!(original.len(), 9);

    let before = device.run(root, &[Right], LOCAL);
    let id = BookId::from_key("9ad7e5a436520384").unwrap();
    let turns = || {
        let record = fs::read_to_string(state.join(format!("statistics/{id}.txt"))).unwrap();
        assert_eq!(record.split_whitespace().nth(3), Some("1"));
    };
    turns();

    // Simulate an accepted external review on this disposable copy only.
    // The opaque test pointer is not a capture from a real KOReader client.
    let map =
        b"sinopia-kosync\t1\tclient-verified\t9ad7e5a436520384\tcb7cb42d05988b4a87504f2163a6af36\n\
                chapter\tbyte\txpointer\texcerpt\n\
                2\t4\t/fixture/reviewed\tOther Key\n";
    let imported = fs::read(root.join(IMPORT)).unwrap();
    let review = sinopia_kosync::verified_passages(&map[..], &imported).unwrap();
    let position = review.entries[0].position;
    assert_eq!(position, REVIEWED);
    {
        let mut store = device.store(&state);
        assert_eq!(store.load(id).unwrap(), Some(LOCAL));
        store.save(id, position).unwrap();
    }
    let check_disk = || {
        assert_eq!(device.store(&state).load(id).unwrap(), Some(REVIEWED));
        let save = state.join(format!("{id}.position"));
        assert_eq!(fs::read_to_string(&save).unwrap(), "2:2:4");
        if matches!(device, Device::Sd) {
            assert_eq!(
                fs::read_to_string(save.with_extension("bak")).unwrap(),
                "2:1:0"
            );
        }
        turns();
        assert!(assets(&state) == original, "dictionary files changed");
        assert!(fs::read(root.join(IMPORT)).unwrap() == EPUB);
    };
    check_disk();
    let visit = device.run(
        root,
        &[
            // Primary slot. Select returns to Other, then Down selects Key.
            Up, Down, Select, Select, Down, Select, Select, Down, Select, Back,
            // Damaged second index. Dismiss the message.
            Up, Down, Select, Down, Select, Back,
            // Third slot. Same word, different definition.
            Up, Down, Select, Down, Down, Select, Down, Down, Select, Back,
        ],
        REVIEWED,
    );
    let page = check_visit(device, &visit);
    assert_ne!(before.last(), Some(&page));
    check_disk();
    assert_eq!(device.run(root, &[], REVIEWED), [page]);
    check_disk();
}

#[test]
fn sd_dictionary_keeps_the_reviewed_passage() {
    exercise(Device::Sd);
}

#[test]
fn kindle_dictionary_keeps_the_reviewed_passage() {
    exercise(Device::Kindle);
}
