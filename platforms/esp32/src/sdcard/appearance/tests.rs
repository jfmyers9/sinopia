use super::*;
use crate::{DEFAULT_SIZE, FONT, checksum};
use alloc::format;
use sinopia_core::{BookId, Frame, PixelFormat};
use sinopia_device::typography::{self, Fonts};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Card(PathBuf);

impl Card {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "sinopia-appearance-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn default_settings() -> TypeSettings {
    TypeSettings {
        font: 0,
        style: TextStyle::new(DEFAULT_SIZE),
    }
}

fn sample(font: usize) -> Preferences {
    Preferences {
        settings: TypeSettings {
            font,
            style: TextStyle {
                font_size: 28,
                margin: 21,
                line_gap: 7,
            },
        },
        justified: true,
    }
}

fn id() -> BookId {
    BookId::from_key("0123456789abcdef").unwrap()
}

#[test]
fn reset_tracks_later_global_changes_and_never_revives_the_legacy_save() {
    let card = Card::new();
    let root = &card.0;
    let fonts = Fonts(FONT);
    let other = BookId::from_key("fedcba9876543210").unwrap();
    let book = Some(id());
    let old = sample(1).settings;
    let global = sample(0);
    assert_eq!(
        load(root, book, &fonts, default_settings()).settings,
        default_settings()
    );
    assert!(!root.join("Sinopia").exists());
    let state = root.join("Sinopia");
    fs::create_dir_all(state.join("sizes")).unwrap();
    let size = state.join(format!("sizes/{}.txt", id()));
    fs::write(&size, "28").unwrap();
    typography::save(&state, id(), old).unwrap();
    store(root, None, &fonts, global).unwrap();
    assert_eq!(load(root, Some(other), &fonts, default_settings()), global);
    assert_eq!(
        load(root, book, &fonts, old),
        Preferences {
            settings: old,
            justified: false
        }
    );
    store(root, book, &fonts, sample(1)).unwrap();
    assert_eq!(load(root, book, &fonts, old), sample(1));
    assert_eq!(load(root, None, &fonts, default_settings()), global);
    reset(root, id()).unwrap();
    assert_eq!(load(root, book, &fonts, old), global);
    let updated = Preferences {
        justified: false,
        ..global
    };
    store(root, None, &fonts, updated).unwrap();
    assert_eq!(load(root, book, &fonts, old), updated);
    assert_eq!(fs::read(size).unwrap(), b"28");
    assert_eq!(typography::load(&state, id(), 28), old);
}

#[test]
fn size_only_legacy_and_reset_before_any_defaults_have_been_written() {
    let card = Card::new();
    let root = &card.0;
    let fonts = Fonts(FONT);
    let state = root.join("Sinopia");
    fs::create_dir_all(state.join("sizes")).unwrap();
    fs::write(state.join("size.txt"), "22").unwrap();
    fs::write(state.join(format!("sizes/{}.bak", id())), "29").unwrap();
    let legacy = TypeSettings {
        font: 0,
        style: TextStyle::new(29),
    };
    assert_eq!(load(root, Some(id()), &fonts, legacy).settings, legacy);
    reset(root, id()).unwrap();
    assert_eq!(
        load(root, Some(id()), &fonts, legacy).settings.style,
        TextStyle::new(22)
    );
}

#[test]
fn torn_or_oversized_record_uses_backup_and_failed_save_preserves_it() {
    let card = Card::new();
    let root = &card.0;
    let fonts = Fonts(FONT);
    let book = Some(id());
    let path = root.join(format!("Sinopia/appearance/{}.txt", id()));
    let get = || load(root, book, &fonts, default_settings());
    store(root, book, &fonts, sample(0)).unwrap();
    store(root, book, &fonts, sample(0)).unwrap();
    assert!(!path.with_extension("bak").exists());
    assert!(fs::metadata(&path).unwrap().len() <= 64);
    store(root, book, &fonts, sample(1)).unwrap();
    fs::rename(&path, path.with_extension("new")).unwrap();
    assert_eq!(get(), sample(0));
    fs::write(&path, [b'0'; 65]).unwrap();
    assert_eq!(get(), sample(0));
    fs::remove_file(path.with_extension("new")).unwrap();
    fs::create_dir(path.with_extension("new")).unwrap();
    assert!(reset(root, id()).is_err());
    assert_eq!(get(), sample(0));
    fs::remove_dir(path.with_extension("new")).unwrap();
    store(root, book, &fonts, sample(1)).unwrap();
    let mut corrupt = fs::read(&path).unwrap();
    corrupt[20] ^= 1;
    fs::write(&path, corrupt).unwrap();
    assert_eq!(get(), sample(0));
    assert!(store(root, book, &fonts, sample(2)).is_err());
    let mut invalid = sample(1);
    invalid.settings.style.margin = u16::MAX;
    assert!(store(root, book, &fonts, invalid).is_err());
    assert_eq!(get(), sample(0));
}

struct Catalog<'a>(&'a [&'a [u8]]);

impl TypeCatalog for Catalog<'_> {
    fn font_count(&self) -> usize {
        self.0.len()
    }
    fn font_name(&self, _: usize) -> &str {
        "A very long label that does not fit on the screen in one line. 日本語の文章が続きます。日本語の文章が続きます。"
    }
    fn font_bytes(&self, index: usize) -> Option<&[u8]> {
        self.0.get(index).copied()
    }
    fn applied(&self, _: TypeSettings) {
        panic!("editor applied a draft")
    }
}

#[test]
fn a_missing_face_can_return_in_a_different_slot() {
    let card = Card::new();
    let root = &card.0;
    let before = Catalog(&[b"serif", b"sans", b"custom"]);
    let after = Catalog(&[b"serif", b"sans", b"other", b"custom"]);
    let missing = Catalog(&[b"serif", b"sans", b"other"]);
    store(root, None, &before, sample(2)).unwrap();
    assert_eq!(load(root, None, &missing, default_settings()), sample(0));
    assert_eq!(load(root, None, &after, default_settings()), sample(3));
}

fn tap(x: u16, y: u16) -> Event {
    Event::Touch(Gesture::Tap(x, y))
}

#[test]
fn touch_keeps_the_existing_aa_controls_and_only_commits_on_apply() {
    let fonts = Fonts(FONT);
    let mut editor = Editor::new(sample(0), false);
    for (x, y) in [(240, 304), (159, 280), (320, 472), (424, 400), (240, 628)] {
        assert_eq!(editor.input(tap(x, y), &fonts), Action::None);
    }
    for (x, y) in [(360, 304), (360, 352), (120, 400), (360, 448), (120, 256)] {
        assert_eq!(editor.input(tap(x, y), &fonts), Action::Redraw);
    }
    let edited = Preferences {
        settings: TypeSettings {
            font: 1,
            style: TextStyle {
                font_size: 29,
                margin: 20,
                line_gap: 8,
            },
        },
        justified: false,
    };
    assert_eq!(editor.input(tap(240, 496), &fonts), Action::Apply(edited));
    let mut book = Editor::new(edited, true);
    assert_eq!(book.input(tap(360, 304), &fonts), Action::Redraw);
    assert_eq!(book.input(tap(240, 544), &fonts), Action::Cancel);
    assert_eq!(book.input(tap(240, 628), &fonts), Action::Reset);
}

#[test]
fn keys_reach_alignment_and_book_reset_and_respect_bounds() {
    let catalog = Catalog(&[b"serif", b"sans"]);
    let mut prefs = sample(0);
    prefs.settings.style.font_size = 64;
    for book in [true, false] {
        let mut editor = Editor::new(prefs, book);
        let mut key = |b| editor.input(Event::Button(b), &catalog);
        assert_eq!(key(Button::Page(Input::Next)), Action::None);
        for _ in 0..4 {
            assert_eq!(key(Button::Tools), Action::Redraw);
        }
        assert_eq!(key(Button::Page(Input::Previous)), Action::Redraw);
        let apply = Action::Apply(Preferences {
            justified: false,
            ..prefs
        });
        assert_eq!(key(Button::Middle), apply);
        assert_eq!(key(Button::Tools), Action::Redraw);
        assert_eq!(
            key(Button::Middle),
            if book { Action::Reset } else { apply }
        );
        assert_eq!(key(Button::HoldMiddle), Action::Cancel);
    }
}

#[test]
fn monochrome_editor_has_distinct_scopes_visible_focus_and_bounded_labels() {
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
    let catalog = Catalog(&[b"one", b"two"]);
    let mut editor = Editor::new(sample(0), false);
    editor.draw(&mut frame, &catalog).unwrap();
    let global = checksum(&frame);
    assert!(
        frame.pixels()[570 * frame.stride()..]
            .iter()
            .all(|&b| b == 255)
    );
    assert_eq!(frame.gray_at(64, 304), 0);
    assert_eq!(frame.gray_at(64, 352), 255);
    assert_eq!(frame.gray_at(56, 628), 255);
    editor.input(Event::Button(Button::Tools), &catalog);
    editor.draw(&mut frame, &catalog).unwrap();
    assert_eq!(frame.gray_at(64, 304), 255);
    assert_eq!(frame.gray_at(64, 352), 0);
    let book = Editor::new(sample(0), true);
    book.draw(&mut frame, &catalog).unwrap();
    assert_ne!(checksum(&frame), global);
    assert_eq!(frame.gray_at(56, 628), 0);
    assert!(
        frame.pixels()[655 * frame.stride()..]
            .iter()
            .all(|&b| b == 255)
    );
    let mut wrong = Frame::with_format(800, 480, PixelFormat::Mono1, 48000).unwrap();
    assert!(book.draw(&mut wrong, &catalog).is_err());
}

#[test]
#[cfg(not(target_os = "espidf"))]
fn largest_spacing_keeps_clear_gutters_in_a_single_existing_frame() {
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
    let mut prefs = sample(0);
    prefs.settings.style.margin = MAX_MARGIN;
    prefs.settings.style.line_gap = MAX_GAP;
    let editor = Editor::new(prefs, true);
    let used = allocation_counter::measure(|| editor.draw(&mut frame, &Fonts(FONT)).unwrap());
    // Requested Rust heap above the existing frame, excluding stack and font data.
    assert_eq!(used.bytes_current, 0);
    assert!(used.bytes_max < 16 * 1024, "{used:?}");
    for cy in [256, 304, 352, 400, 448] {
        for y in cy - HALF..cy + HALF {
            for x in (160..165).chain(315..320) {
                assert_eq!(frame.gray_at(x, y), 255, "ink at {x}, {y}");
            }
        }
    }
}

#[test]
fn wrong_scope_and_unfinished_writes_cannot_change_another_book() {
    let card = Card::new();
    let root = &card.0;
    let fonts = Fonts(FONT);
    let other = BookId::from_key("0000000000000001").unwrap();
    store(root, None, &fonts, sample(0)).unwrap();
    store(root, Some(id()), &fonts, sample(1)).unwrap();
    let dir = root.join("Sinopia/appearance");
    let staging = dir.join(format!("{other}.new"));
    fs::copy(dir.join(format!("{}.txt", id())), &staging).unwrap();
    let read = || load(root, Some(other), &fonts, default_settings());
    assert_eq!(read(), sample(0));
    fs::rename(&staging, staging.with_extension("txt")).unwrap();
    assert_eq!(read(), sample(0));
}

#[test]
fn applying_at_a_saved_passage_does_not_replace_progress_or_start_a_session() {
    use sinopia_core::{Publication, ReadingPosition};
    use sinopia_storage::record;
    use std::rc::Rc;
    let card = Card::new();
    let root = &card.0;
    let state = root.join("Sinopia");
    fs::create_dir(&state).unwrap();
    let book = Rc::new(Publication::open(crate::BOOK).unwrap());
    let id = book.book_id();
    let saved = ReadingPosition {
        chapter: Some(1),
        byte_offset: 4,
    };
    let position = state.join(format!("{id}.position"));
    fs::write(&position, record::encode(saved)).unwrap();
    let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
    let fonts = Fonts(FONT);
    let mut editor = Editor::new(
        Preferences {
            settings: default_settings(),
            justified: false,
        },
        true,
    );
    for cy in [304, 352, 400, 448] {
        assert_eq!(editor.input(tap(360, cy), &fonts), Action::Redraw);
    }
    let Action::Apply(draft) = editor.input(tap(240, 496), &fonts) else {
        panic!()
    };
    let restore = |settings| {
        let mut screen = fonts
            .open(&book, 1, &frame, settings, DEFAULT_SIZE)
            .unwrap();
        assert!(screen.restore(saved).unwrap());
        assert_eq!(screen.anchor(), saved);
        assert_eq!(screen.settings(), settings);
    };
    restore(draft.settings);
    store(root, Some(id), &fonts, draft).unwrap();
    let reopened = load(root, Some(id), &fonts, default_settings());
    assert_eq!(reopened, draft);
    restore(reopened.settings);
    assert_eq!(fs::read_to_string(position).unwrap(), record::encode(saved));
    assert!(!state.join("statistics").exists());
}
