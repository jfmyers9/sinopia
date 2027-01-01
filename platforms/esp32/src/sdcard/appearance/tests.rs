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
        quiet: false,
        layout: LayoutOptions {
            indent_mode: IndentMode::Auto,
            ..Default::default()
        },
    }
}

fn id() -> BookId {
    BookId::from_key("0123456789abcdef").unwrap()
}

#[test]
fn fresh_defaults_apply_without_writes_and_saved_opt_out_wins() {
    let card = Card::new();
    let root = &card.0;
    let fonts = Fonts(FONT);
    let get = |book| load(root, book, &fonts, default_settings());
    let fresh = get(None);
    assert!(fresh.justified && fresh.layout.hyphenate);
    assert_eq!(fresh.layout.indent_mode, IndentMode::Auto);
    assert!(!fresh.layout.ignore_publisher_spacing);
    assert_eq!(get(Some(id())), fresh);
    assert!(!root.join("Sinopia").exists());

    let mut off = fresh;
    off.justified = false;
    off.layout.hyphenate = false;
    store(root, Some(id()), &fonts, off).unwrap();
    assert_eq!(get(Some(id())), off);
    assert_eq!(get(None), fresh);
    reset(root, id()).unwrap();
    assert_eq!(get(Some(id())), fresh);
    store(root, None, &fonts, off).unwrap();
    assert_eq!(get(None), off);
    assert_eq!(get(Some(id())), off);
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
            justified: false,
            quiet: false,
            layout: LayoutOptions {
                indent_mode: IndentMode::Auto,
                ..Default::default()
            },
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
fn touch_respects_control_bounds_and_only_commits_on_apply() {
    let fonts = Fonts(FONT);
    let mut editor = Editor::new(sample(0), false);
    for (x, y) in [(320, 224), (159, 280), (311, 480), (460, 416), (240, 672)] {
        assert_eq!(editor.input(tap(x, y), &fonts), Action::None);
    }
    for (x, y) in [
        (420, 224),
        (240, 160),
        (240, 202),
        (240, 416),
        (420, 352),
        (240, 480),
    ] {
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
        quiet: false,
        layout: LayoutOptions {
            indent_mode: IndentMode::Auto,
            ..Default::default()
        },
    };
    assert_eq!(editor.input(tap(340, 748), &fonts), Action::Apply(edited));
    let mut book = Editor::new(edited, true);
    assert_eq!(book.input(tap(420, 224), &fonts), Action::Redraw);
    assert_eq!(book.input(tap(110, 748), &fonts), Action::Cancel);
    assert_eq!(book.input(tap(240, 672), &fonts), Action::Reset);
}

#[test]
fn both_scopes_keep_the_page_mode_draft_until_apply() {
    let fonts = Fonts(FONT);
    let mut quiet = sample(0);
    assert_eq!(quiet.page_label(), "Book page");
    quiet.quiet = true;
    assert_eq!(quiet.page_label(), "Quiet page");
    for (book, usb) in [(false, false), (false, true), (true, false)] {
        let mut touch = Editor::new(sample(0), book).with_usb(usb);
        assert_eq!(touch.input(tap(312, MODE as u16), &fonts), Action::None);
        assert_eq!(touch.input(tap(336, MODE as u16), &fonts), Action::Redraw);
        assert_eq!(touch.input(tap(336, MODE as u16), &fonts), Action::None);
        assert_eq!(touch.input(tap(340, 748), &fonts), Action::Apply(quiet));
        assert_eq!(touch.input(tap(240, MODE as u16), &fonts), Action::Redraw);
        assert_eq!(touch.input(tap(110, 748), &fonts), Action::Cancel);
        let mut keys = Editor::new(sample(0), book).with_usb(usb);
        let mut key = |b| keys.input(Event::Button(b), &fonts);
        for _ in 0..(5 + usize::from(book || usb)) {
            assert_eq!(key(Button::Tools), Action::Redraw);
        }
        assert_eq!(key(Button::Page(Input::Next)), Action::Redraw);
        assert_eq!(key(Button::Middle), Action::Apply(quiet));
        assert_eq!(key(Button::Page(Input::Previous)), Action::Redraw);
        assert_eq!(key(Button::Middle), Action::Apply(sample(0)));
    }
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
    assert_eq!(frame.gray_at(10, 224), 0);
    assert_eq!(frame.gray_at(10, 160), 255);
    assert!(frame.pixels()[640 * 60..704 * 60].iter().all(|&b| b == 255));
    editor.input(Event::Button(Button::Tools), &catalog);
    editor.draw(&mut frame, &catalog).unwrap();
    assert_eq!(frame.gray_at(10, 224), 255);
    assert_eq!(frame.gray_at(10, 160), 0);
    let book = Editor::new(sample(0), true);
    book.draw(&mut frame, &catalog).unwrap();
    assert_ne!(checksum(&frame), global);
    assert!(frame.pixels()[640 * 60..704 * 60].iter().any(|&b| b != 255));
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
    for cy in [224, 288, 352, 416, 480, 544] {
        for y in cy - HALF..cy + HALF {
            for x in (164..168).chain(456..460) {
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
            quiet: false,
            layout: LayoutOptions {
                indent_mode: IndentMode::Auto,
                ..Default::default()
            },
        },
        true,
    );
    for (x, cy) in [(420, 224), (240, 160), (240, 202), (420, 416), (420, 352)] {
        assert_eq!(editor.input(tap(x, cy), &fonts), Action::Redraw);
    }
    let Action::Apply(draft) = editor.input(tap(340, 748), &fonts) else {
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

#[test]
fn version_one_migrates_only_on_apply_and_survives_a_torn_upgrade() {
    let card = Card::new();
    let fonts = Fonts(FONT);
    let book = Some(id());
    let dir = card.0.join("Sinopia/appearance");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{}.txt", id()));
    let face = typography::face_id(&fonts, 1).unwrap();
    let fields = format!("1 {} {face:016x} 28 21 7 1", id());
    let original = format!("{fields} {:08x}\n", crc32fast::hash(fields.as_bytes()));
    fs::write(&path, &original).unwrap();
    let get = || load(&card.0, book, &fonts, default_settings());
    let old = get();
    assert_eq!(old, sample(1));
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    assert!(!path.with_extension("bak").exists());
    let mut advanced = old;
    advanced.quiet = true;
    advanced.layout = LayoutOptions {
        left: Some(0),
        right: Some(MAX_MARGIN),
        top: None,
        bottom: Some(25),
        paragraph_gap: MAX_GAP,
        indent: MAX_INDENT,
        indent_mode: IndentMode::Fixed,
        ignore_publisher_spacing: false,
        bold: true,
        hyphenate: true,
    };
    store(&card.0, book, &fonts, advanced).unwrap();
    assert_eq!(get(), advanced);
    let encoded = fs::read(&path).unwrap();
    assert_eq!(encoded.len(), 64);
    assert!(encoded.starts_with(b"2 "));
    // Four flags on, including Quiet, still fit one hexadecimal digit.
    assert_eq!(encoded[53], b'f');
    assert_eq!(
        fs::read_to_string(path.with_extension("bak")).unwrap(),
        original
    );
    for cut in [0, 16, 45, 63] {
        fs::write(&path, &encoded[..cut]).unwrap();
        assert_eq!(get(), old);
    }
    store(&card.0, None, &fonts, advanced).unwrap();
    reset(&card.0, id()).unwrap();
    assert_eq!(get(), advanced);
    assert!(!overrides(&card.0, id()));
    let mut bad = advanced;
    bad.layout.top = Some(255);
    assert!(store(&card.0, book, &fonts, bad).is_err());
    assert!(!overrides(&card.0, id()));
}

#[test]
fn old_v2_records_retain_their_flags_and_default_to_book_page() {
    let card = Card::new();
    let fonts = Fonts(FONT);
    let dir = card.0.join("Sinopia/appearance");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("global.txt");
    let face = typography::face_id(&fonts, 0).unwrap();
    // A pre-Quiet v2 record with justification, bold and hyphenation.
    let fields = format!("2 global {face:016x}1c1507ffffffff00007");
    let old = format!("{fields} {:08x}\n", crc32fast::hash(fields.as_bytes()));
    fs::write(&path, &old).unwrap();
    let mut expected = sample(0);
    expected.layout.bold = true;
    expected.layout.hyphenate = true;
    let get = || load(&card.0, Some(id()), &fonts, default_settings());
    assert_eq!(get(), expected);
    assert_eq!(fs::read_to_string(&path).unwrap(), old);
    let quiet = Preferences {
        quiet: true,
        ..expected
    };
    store(&card.0, None, &fonts, quiet).unwrap();
    assert_eq!(get(), quiet);
    assert_eq!(fs::read_to_string(path.with_extension("bak")).unwrap(), old);
    fs::write(&path, "interrupted").unwrap();
    assert_eq!(get(), expected);
}

#[test]
fn keys_and_taps_edit_the_same_advanced_draft_in_both_scopes() {
    let fonts = Fonts(FONT);
    for book in [true, false] {
        let mut touch = Editor::new(sample(0), book).with_usb(true);
        let mut keys = Editor::new(sample(0), book).with_usb(true);
        let chord = Event::Button(Button::Tools);
        assert_eq!(touch.input(tap(240, 608), &fonts), Action::Redraw);
        for _ in 0..7 {
            assert_eq!(keys.input(chord, &fonts), Action::Redraw);
        }
        let mut expected = sample(0);
        expected.layout = LayoutOptions {
            left: Some(22),
            right: Some(20),
            top: Some(22),
            bottom: Some(20),
            paragraph_gap: 1,
            indent: 0,
            indent_mode: IndentMode::Fixed,
            ignore_publisher_spacing: true,
            bold: true,
            hyphenate: true,
        };
        for (row, y) in [128, 192, 256, 320, 384, 448, 512, 576, 640]
            .into_iter()
            .enumerate()
        {
            if row > 0 {
                assert_eq!(keys.input(chord, &fonts), Action::Redraw);
            }
            let decrease = matches!(row, 1 | 3 | 8);
            let key = if decrease {
                Input::Previous
            } else {
                Input::Next
            };
            assert_eq!(
                keys.input(Event::Button(Button::Page(key)), &fonts),
                Action::Redraw
            );
            assert_eq!(
                touch.input(tap(if decrease { 240 } else { 420 }, y), &fonts),
                Action::Redraw
            );
            assert_eq!(touch.draft, keys.draft);
        }
        assert_eq!(keys.draft, expected);
        assert_eq!(touch.input(tap(340, 748), &fonts), Action::Redraw);
        assert_eq!(touch.input(tap(340, 748), &fonts), Action::Apply(expected));
        assert_eq!(touch.input(tap(240, 608), &fonts), Action::Redraw);
        assert_eq!(touch.input(tap(240, 128), &fonts), Action::Redraw);
        assert_eq!(touch.draft.layout.left, None);
        // Reset advanced values inside the draft, without resetting the book or opening USB.
        let mut reset = sample(0);
        reset.layout.hyphenate = true;
        assert_eq!(touch.input(tap(240, 576), &fonts), Action::Redraw);
        assert!(!touch.draft.layout.hyphenate);
        assert_eq!(touch.input(tap(110, 748), &fonts), Action::Redraw);
        assert_eq!(touch.draft, reset);
        assert_eq!(touch.input(tap(340, 748), &fonts), Action::Redraw);
        assert_eq!(touch.input(tap(110, 748), &fonts), Action::Cancel);
        assert_eq!(keys.input(chord, &fonts), Action::Redraw);
        assert_eq!(
            keys.input(Event::Button(Button::Middle), &fonts),
            Action::Redraw
        );
        assert_eq!(keys.draft, reset);
    }
}

#[cfg(not(target_os = "espidf"))]
#[test]
fn advanced_labels_leave_clear_gutters_and_use_one_strip() {
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
    let mut prefs = sample(0);
    prefs.layout = LayoutOptions {
        left: Some(160),
        right: Some(160),
        top: Some(160),
        bottom: Some(160),
        paragraph_gap: MAX_GAP,
        indent: MAX_INDENT,
        indent_mode: IndentMode::Fixed,
        ignore_publisher_spacing: false,
        bold: true,
        hyphenate: true,
    };
    let fonts = Fonts(FONT);
    let mut editor = Editor::new(prefs, true);
    editor.input(tap(240, 608), &fonts);
    let used = allocation_counter::measure(|| editor.draw(&mut frame, &fonts).unwrap());
    assert!(used.bytes_max < 16 * 1024, "{used:?}");
    assert_eq!(used.bytes_current, 0);
    let labels = sinopia_core::controls::bookshelf::Labels::new(sinopia_fonts::SANS).unwrap();
    assert_eq!(labels.fit(26., "Book spacing", 140), "Book spacing".len());
    for (_, cy) in ADVANCED {
        for y in cy - HALF..cy + HALF {
            for x in (164..168).chain(456..460) {
                assert_eq!(frame.gray_at(x, y), 255, "ink at {x}, {y}");
            }
        }
    }
}

#[test]
fn confirmed_sync_and_chapter_changes_keep_the_active_layout_not_later_card_edits() {
    use crate::{
        sdcard::{Session, three_button_labels},
        x4::daily::footer::BOTTOM_INSET,
    };
    use sinopia_core::{Display, ReadingPosition};
    use std::io;
    struct Panel;
    impl Display for Panel {
        type Error = io::Error;
        fn present(&mut self, frame: &Frame) -> io::Result<()> {
            assert!(frame.pixels().iter().any(|&b| b != 255));
            Ok(())
        }
    }
    let card = Card::new();
    let root = &card.0;
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
    fs::write(root.join("clock.epub"), crate::BOOK).unwrap();
    let mut prefs = sample(0);
    prefs.layout.left = Some(35);
    prefs.layout.bold = true;
    prefs.quiet = true;
    store(root, None, &Fonts(FONT), prefs).unwrap();
    fs::write(root.join("Sinopia/last.txt"), "clock.epub").unwrap();
    let mut session =
        Session::mounted_with_footer(root, &frame, BOTTOM_INSET, None, three_button_labels)
            .unwrap();
    session.presented();
    let previous = session.displayed().unwrap();
    // Navigation must use the layout actually displayed, even if opening
    // the original preference needed the reader's fallback layout.
    let active = Preferences::current(&session);
    assert!(active.quiet);
    store(root, None, &Fonts(FONT), sample(1)).unwrap();
    session.suspend_reading();
    let target = ReadingPosition {
        chapter: Some(1),
        byte_offset: 4,
    };
    session
        .restore_sync(&mut frame, &mut Panel, previous, target)
        .unwrap();
    assert_eq!(session.displayed(), Some(target));
    assert_eq!(Preferences::current(&session), active);
    session.suspend_reading();
    session.jump_chapter(&mut frame, &mut Panel, 2).unwrap();
    assert_eq!(Preferences::current(&session), active);
    assert!(
        frame.pixels()[752 * frame.stride()..]
            .iter()
            .all(|&byte| byte == 255)
    );
    assert_eq!(session.tools().totals().turns, 0);
}

#[test]
fn live_sample_and_preview_reflow_without_committing_the_draft() {
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
    let mut editor = Editor::new(sample(0), false);
    let fonts = Fonts(FONT);
    editor.draw(&mut frame, &fonts).unwrap();
    let strip = frame.pixels()[72 * 60..124 * 60].to_vec();
    assert!(strip.iter().any(|&n| n != 255));
    for event in [tap(420, 224), tap(420, 288)] {
        assert_eq!(editor.input(event, &fonts), Action::Redraw);
    }
    editor.draw(&mut frame, &fonts).unwrap();
    assert_ne!(strip, &frame.pixels()[72 * 60..124 * 60]);
    let edited = checksum(&frame);
    let draft = editor.draft;
    assert!(draft.layout.bold);
    assert_eq!(editor.input(tap(380, 38), &fonts), Action::Redraw);
    editor.draw(&mut frame, &fonts).unwrap();
    assert_ne!(checksum(&frame), edited);
    assert_eq!(editor.input(tap(340, 748), &fonts), Action::Redraw);
    editor.draw(&mut frame, &fonts).unwrap();
    assert_eq!(checksum(&frame), edited);
    assert_eq!(editor.draft, draft);
    assert_eq!(editor.input(tap(110, 748), &fonts), Action::Cancel);
}

#[test]
fn picker_pages_through_installed_fonts_and_back_discards_highlight() {
    let fonts = Catalog(&[b"face".as_slice(); 10]);
    let mut editor = Editor::new(sample(0), true);
    for event in [
        tap(220, 160),
        tap(340, 748),
        Event::Button(Button::HoldMiddle),
    ] {
        assert_eq!(editor.input(event, &fonts), Action::Redraw);
    }
    assert_eq!(editor.draft, sample(0));
    for event in [tap(220, 160), tap(340, 748), tap(220, 202)] {
        assert_eq!(editor.input(event, &fonts), Action::Redraw);
    }
    assert_eq!(editor.draft, sample(9));
}

#[test]
fn preview_borrows_the_passage_and_page_keys_adjust_without_changing_focus() {
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
    let mut editor = Editor::new(sample(0), true);
    let fonts = Fonts(FONT);
    let passage = "An unfamiliar harbour. ".repeat(128);
    editor.input(tap(240, 608), &fonts);
    let before = editor.draft;
    editor.input(tap(380, 38), &fonts);
    let used = allocation_counter::measure(|| {
        editor
            .draw_with_passage(&mut frame, &fonts, &passage)
            .unwrap()
    });
    // Existing frame, font, stack and borrowed page excluded.
    assert!(used.bytes_max < 16 * 1024, "{used:?}");
    assert_eq!(used.bytes_current, 0);
    let checksum_before = checksum(&frame);
    editor.draw(&mut frame, &fonts).unwrap();
    assert_ne!(checksum_before, checksum(&frame));
    assert_eq!(
        editor.input(Event::Button(Button::Page(Input::Next)), &fonts),
        Action::Redraw
    );
    assert_eq!(
        editor.draft.settings.style.font_size,
        before.settings.style.font_size + 1
    );
    editor.input(tap(55, 746), &fonts);
    assert_eq!(editor.draft, before);
    editor.input(Event::Button(Button::Middle), &fonts);
    assert!(editor.advanced() && !editor.preview);
    for _ in 0..=ADVANCED.len() {
        editor.input(Event::Button(Button::Tools), &fonts);
    }
    assert!(editor.focus == ShowPreview);
    editor.input(Event::Button(Button::Middle), &fonts);
    assert!(editor.preview);
    editor.input(Event::Button(Button::HoldMiddle), &fonts);
    assert!(!editor.preview);
    editor.input(Event::Button(Button::Tools), &fonts);
    assert!(editor.focus == Type(Size));
}

#[test]
fn preview_is_reachable_and_reversible_with_buttons_alone() {
    let fonts = Fonts(FONT);
    for book in [true, false] {
        let original = sample(0);
        let mut editor = Editor::new(original, book).with_usb(true);
        // Five steps to book reset / USB, two to advanced settings, then
        // pass each advanced field and the layout reset to reach Preview.
        for _ in 0..(7 + ADVANCED.len() + 1) {
            assert_eq!(
                editor.input(Event::Button(Button::Tools), &fonts),
                Action::Redraw
            );
        }
        let mut press = |key| editor.input(Event::Button(key), &fonts);
        assert_eq!(press(Button::Middle), Action::Redraw);
        assert_eq!(press(Button::Page(Input::Next)), Action::Redraw);
        assert_eq!(press(Button::Page(Input::Previous)), Action::Redraw);
        assert_eq!(press(Button::Middle), Action::Redraw); // leave preview
        assert_eq!(press(Button::Tools), Action::Redraw); // wrap to Size
        assert_eq!(press(Button::Middle), Action::Apply(original));
    }
}

#[test]
fn fixed_zero_is_distinct_from_auto_across_apply_reload_and_reset() {
    let fonts = Fonts(FONT);
    let card = Card::new();
    let mut editor = Editor::new(sample(0), true);
    let inc = tap(420, 448);
    let dec = tap(240, 448);
    assert_eq!(editor.input(tap(240, 608), &fonts), Action::Redraw);
    for (event, mode, indent) in [
        (inc, IndentMode::Fixed, 0),
        (inc, IndentMode::Fixed, 1),
        (dec, IndentMode::Fixed, 0),
        (dec, IndentMode::Auto, 0),
        (inc, IndentMode::Fixed, 0),
    ] {
        assert_eq!(editor.input(event, &fonts), Action::Redraw);
        assert_eq!(editor.draft.layout.indent_mode, mode);
        assert_eq!(editor.draft.layout.indent, indent);
    }
    assert_eq!(editor.input(tap(340, 748), &fonts), Action::Redraw);
    let Action::Apply(draft) = editor.input(tap(340, 748), &fonts) else {
        panic!()
    };
    let book = Some(id());
    let path = card.0.join(format!("Sinopia/appearance/{}.txt", id()));
    store(&card.0, book, &fonts, draft).unwrap();
    let get = || load(&card.0, book, &fonts, default_settings());
    assert_eq!(get(), draft);
    let data = fs::read(&path).unwrap();
    assert_eq!(data.len(), 64);
    assert!(data.starts_with(b"3 "));
    for (mode, px) in [
        (IndentMode::Auto, 0),
        (IndentMode::Fixed, 0),
        (IndentMode::Fixed, MAX_INDENT),
    ] {
        let mut changed = draft;
        changed.layout.indent = px;
        changed.layout.indent_mode = mode;
        changed.layout.ignore_publisher_spacing = true;
        changed.layout.paragraph_gap = MAX_GAP;
        store(&card.0, book, &fonts, changed).unwrap();
        assert_eq!(get(), changed);
    }
    reset(&card.0, id()).unwrap();
    assert_eq!(get().layout, Preferences::default_layout());
}

#[test]
fn only_valid_spacing_codes_survive_the_record_checksum() {
    let fonts = Fonts(FONT);
    let card = Card::new();
    let dir = card.0.join("Sinopia/appearance");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("global.txt");
    let face = typography::face_id(&fonts, 1).unwrap();
    let write = |version, byte| {
        let fields = format!("{version} global {face:016x}1c1507ffffffff00{byte:02x}7");
        fs::write(
            &path,
            format!("{fields} {:08x}\n", crc32fast::hash(fields.as_bytes())),
        )
        .unwrap();
    };
    let get = || load(&card.0, None, &fonts, default_settings());
    let fallback = get();
    for (version, code) in [(2, 97), (2, 128), (3, 96), (3, 98), (3, 255)] {
        write(version, code);
        assert_eq!(get(), fallback);
    }
    write(2, 22);
    let prefs = get();
    assert_eq!(prefs.layout.indent_mode, IndentMode::Fixed);
    assert_eq!(prefs.layout.indent, 22);
    assert!(!prefs.layout.ignore_publisher_spacing);
}
