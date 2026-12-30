use super::*;
use sinopia_core::{
    PixelFormat, ProgressStore, Publication, ReadingPosition,
    controls::{Change, Command::*, ReaderScreen},
};
use sinopia_storage::{FileCache, FileProgressStore};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        // Parallel tests can share the same system clock tick on macOS.
        Self(
            tempfile::Builder::new()
                .prefix("sinopia-aa-")
                .tempdir()
                .unwrap()
                .keep(),
        )
    }

    fn load(&self, frame: &Frame, options: Overrides) -> Typography {
        Typography::load(frame, 24, options, Some(self.0.clone())).unwrap()
    }

    fn epub<'a>(&self, typography: &'a Typography, frame: &Frame) -> ReaderScreen<'a> {
        let bytes = include_bytes!("../../tests/fixtures/the-tide-clock.epub");
        let cache = FileCache::open(self.0.join("cache")).unwrap();
        let book = Publication::open(&bytes[..]).unwrap().with_cache(cache);
        let mut progress = FileProgressStore::new(self.0.join("progress"));
        let saved = book.saved_position(&mut progress).unwrap();
        let chapter = saved.and_then(|pos| pos.chapter).unwrap_or(1);
        let (font, style) = typography.layout();
        let reader =
            TextReader::from_publication(book.into(), chapter as usize, font, frame, style)
                .unwrap();
        let mut screen = typography.screen(reader);
        if let Some(position) = saved {
            assert!(screen.restore(position).unwrap());
        }
        screen
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn assert_passage(screen: &ReaderScreen<'_>, anchor: ReadingPosition) {
    assert_eq!(screen.anchor(), anchor);
    assert_eq!(screen.reader().position().chapter, anchor.chapter);
    assert!(
        screen
            .reader()
            .page_range()
            .contains(&(anchor.byte_offset as usize))
    );
}

#[test]
fn aa_survives_restart_reordered_fonts_cache_loss_and_a_missing_font() {
    for (width, height) in [(480, 800), (800, 480)] {
        let mut frame = Frame::with_format(width, height, PixelFormat::Mono1, 48000).unwrap();
        let fixture = Fixture::new();
        let fonts = fixture.0.join("fonts");
        fs::create_dir(&fonts).unwrap();
        let custom = fonts.join("Reader Serif.TTF");
        fs::write(&custom, DEFAULT_FONT).unwrap();
        let style = TextStyle {
            font_size: 26,
            margin: 30,
            line_gap: 7,
        };
        let anchor = {
            let typography = fixture.load(
                &frame,
                Overrides {
                    size: Some(25),
                    ..Default::default()
                },
            );
            assert_eq!(typography.font_count(), 3);
            assert_eq!(typography.font_name(2), "Reader Serif");
            let mut screen = fixture.epub(&typography, &frame);
            assert_eq!(screen.handle(Right, &frame), Ok(Change::Turned));
            let anchor = screen.anchor();
            assert!(anchor.byte_offset > 0);
            FileProgressStore::new(fixture.0.join("progress"))
                .save(screen.reader().book_id(), anchor)
                .unwrap();
            screen.render(&mut frame, DEFAULT_FONT).unwrap();
            let page = frame.pixels().to_vec();
            for command in [
                Menu, Right, Down, Right, Right, Down, Left, Down, Right, Down,
            ] {
                screen.handle(command, &frame).unwrap();
            }
            screen.render(&mut frame, DEFAULT_FONT).unwrap();
            assert_ne!(frame.pixels(), page);
            assert_eq!(frame.pixels().len(), 48000);
            assert!(!fixture.0.join(FILE).exists());
            assert_eq!(screen.handle(Select, &frame), Ok(Change::Reflow));
            assert_eq!(screen.settings(), TypeSettings { font: 2, style });
            assert_eq!(
                read_settings(&fixture.0),
                Some((style, Face::File(custom.clone())))
            );
            assert_passage(&screen, anchor);
            // Repeated changes use the initial byte even when the new page starts earlier.
            for direction in [Right, Left] {
                for command in [Menu, Down, Down, direction] {
                    screen.handle(command, &frame).unwrap();
                }
                assert_eq!(screen.handle(Select, &frame), Ok(Change::Reflow));
                assert_passage(&screen, anchor);
            }
            anchor
        };
        fs::write(fonts.join("Another.ttf"), DEFAULT_FONT).unwrap();
        for cold in [false, true] {
            if cold {
                fs::remove_dir_all(fixture.0.join("cache")).unwrap();
            }
            let typography = fixture.load(&frame, Overrides::default());
            let mut screen = fixture.epub(&typography, &frame);
            assert_eq!(screen.settings(), TypeSettings { font: 3, style });
            assert_passage(&screen, anchor);
            for command in [Menu, Left, Down, Left, Back] {
                screen.handle(command, &frame).unwrap();
            }
            assert_eq!(
                read_settings(&fixture.0),
                Some((style, Face::File(custom.clone())))
            );
            assert_eq!(screen.settings(), TypeSettings { font: 3, style });
        }
        fs::remove_file(custom).unwrap();
        let typography = fixture.load(&frame, Overrides::default());
        let mut screen = fixture.epub(&typography, &frame);
        assert_eq!(screen.settings(), TypeSettings { font: 0, style });
        assert_passage(&screen, anchor);
        let before = screen.reader().page_range();
        assert_eq!(screen.handle(Left, &frame), Ok(Change::Turned));
        assert_eq!(screen.handle(Right, &frame), Ok(Change::Turned));
        assert_eq!(screen.reader().page_range(), before);
    }
}

fn text<'a>(typography: &'a Typography, frame: &Frame) -> ReaderScreen<'a> {
    let (font, style) = typography.layout();
    let book = include_str!("../../tests/fixtures/the-tide-clock.txt");
    typography.screen(TextReader::new(book, font, frame, style).unwrap())
}

#[test]
fn explicit_options_override_individual_fields_but_only_apply_writes_them() {
    let frame = Frame::new(480, 800, 384000).unwrap();
    let fixture = Fixture::new();
    let custom = fixture.0.join("Outside folder.ttf");
    fs::write(&custom, DEFAULT_FONT).unwrap();
    let saved = TextStyle {
        font_size: 32,
        margin: 18,
        line_gap: 12,
    };
    save_settings(&fixture.0, saved, "").unwrap();
    let overrides = Overrides {
        per_book: false,
        builtin: None,
        font: Some(custom.clone()),
        size: Some(26),
        line_gap: Some(0),
        margin: None,
        ..Overrides::default()
    };
    let typography = fixture.load(&frame, overrides);
    let mut screen = text(&typography, &frame);
    let style = TextStyle {
        font_size: 26,
        margin: 18,
        line_gap: 0,
    };
    assert_eq!(screen.settings(), TypeSettings { font: 2, style });
    screen.handle(Menu, &frame).unwrap();
    screen.handle(Back, &frame).unwrap();
    assert_eq!(read_settings(&fixture.0), Some((saved, Face::Builtin(0))));
    screen.handle(Menu, &frame).unwrap();
    assert_eq!(screen.handle(Select, &frame), Ok(Change::Closed));
    assert_eq!(read_settings(&fixture.0), Some((style, Face::File(custom))));
    let reopened = fixture.load(&frame, Overrides::default());
    let mut next = text(&reopened, &frame);
    assert_eq!(next.settings(), screen.settings());
    for command in [Menu, Down, Right, Select] {
        next.handle(command, &frame).unwrap();
    }
    assert_eq!(read_settings(&fixture.0), Some((style, Face::Builtin(0))));
}

#[test]
fn corrupt_preferences_invalid_fonts_and_write_failures_leave_the_book_readable() {
    let fixture = Fixture::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    for contents in ["garbage", "42 600 1\n", "0 1 2\n"] {
        fs::write(fixture.0.join(FILE), contents).unwrap();
        let typography = fixture.load(&frame, Overrides::default());
        assert_eq!(
            text(&typography, &frame).settings().style,
            TextStyle::new(24)
        );
    }
    let invalid = fixture.0.join("broken.ttf");
    fs::write(&invalid, b"broken font").unwrap();
    save_settings(&fixture.0, TextStyle::new(25), invalid.to_str().unwrap()).unwrap();
    let typography = fixture.load(&frame, Overrides::default());
    let mut screen = text(&typography, &frame);
    assert_eq!(
        screen.settings(),
        TypeSettings {
            font: 0,
            style: TextStyle::new(25)
        }
    );
    // A directory blocking the rename simulates a settings write failure even as root.
    fs::remove_file(fixture.0.join(FILE)).unwrap();
    fs::create_dir(fixture.0.join(FILE)).unwrap();
    screen.handle(Menu, &frame).unwrap();
    screen.handle(Right, &frame).unwrap();
    assert_eq!(screen.handle(Select, &frame), Ok(Change::Reflow));
    assert_eq!(screen.size(), 26);
    assert_eq!(text(&typography, &frame).size(), 26);
    assert_eq!(screen.handle(Right, &frame), Ok(Change::Turned));
}

fn per_book() -> Overrides {
    Overrides {
        per_book: true,
        ..Default::default()
    }
}

#[test]
fn library_applies_settings_by_content_before_resume_across_restart_and_rename() {
    use crate::{library::reader::Options, progress::statistics::Statistics};
    use sinopia_core::EpubLimits;
    for (width, height) in [(480, 800), (800, 480)] {
        let mut frame = Frame::with_format(width, height, PixelFormat::Mono1, 48000).unwrap();
        let fixture = Fixture::new();
        let plain = fixture.0.join("book.txt");
        let epub = fixture.0.join("other.epub");
        let renamed = fixture.0.join("renamed.epub");
        fs::write(
            &plain,
            include_bytes!("../../tests/fixtures/the-tide-clock.txt"),
        )
        .unwrap();
        fs::write(
            &epub,
            include_bytes!("../../tests/fixtures/the-tide-clock.epub"),
        )
        .unwrap();
        let global = TextStyle::new(24);
        save_settings(&fixture.0, global, "").unwrap();
        let progress = || FileProgressStore::new(fixture.0.join("progress"));
        let cache = || Some(FileCache::open(fixture.0.join("cache")).unwrap());
        let types = fixture.load(&frame, per_book());
        let options = Options {
            typography: &types,
            limits: EpubLimits::default(),
        };
        let open = |path: &Path, frame: &Frame| {
            options
                .open(path, frame, Some(progress()), cache, Statistics::new(None))
                .unwrap()
        };
        let (a, mut first) = open(&plain, &frame);
        let (b, mut second) = open(&epub, &frame);
        // Both screens are live. Apply on the earlier one after opening the other.
        assert_ne!(a, b);
        let mut pages = Vec::new();
        for (id, view, step) in [(a, &mut first, Right), (b, &mut second, Left)] {
            assert_eq!(view.command(Right, &frame), Change::Turned);
            let saved = progress().load(id).unwrap().unwrap();
            for command in [Menu, step, step, Down] {
                view.command(command, &frame);
            }
            if id == b {
                view.command(Right, &frame); // The renamed EPUB uses Sans.
            }
            for command in [Down, step, Down, step] {
                view.command(command, &frame);
            }
            assert_eq!(view.command(Select, &frame), Change::Reflow);
            assert_eq!(progress().load(id).unwrap(), Some(saved));
            assert_eq!(types.layout().1, global);
            view.draw(&mut frame);
            pages.push(frame.pixels().to_vec());
        }
        assert_eq!(read_settings(&fixture.0), Some((global, Face::Builtin(0))));
        for (id, face, size, margin, line_gap) in [(a, 0, 26, 31, 7), (b, 1, 22, 29, 5)] {
            let style = TextStyle {
                font_size: size,
                margin,
                line_gap,
            };
            assert_eq!(
                read_settings(&book_dir(&fixture.0, id)),
                Some((style, Face::Builtin(face)))
            );
        }
        drop((first, second));
        fs::rename(epub, &renamed).unwrap();
        for (i, path) in [&plain, &renamed].iter().enumerate() {
            let (_, view) = open(path, &frame);
            view.draw(&mut frame);
            assert!(frame.pixels() == pages[i]);
        }
        // Rebuild the catalog and the EPUB page cache from scratch.
        fs::remove_dir_all(fixture.0.join("cache")).unwrap();
        let restarted = fixture.load(&frame, per_book());
        let fresh = Options {
            typography: &restarted,
            limits: EpubLimits::default(),
        };
        for (i, path) in [&plain, &renamed].iter().enumerate() {
            let (id, view) = fresh
                .open(path, &frame, Some(progress()), cache, Statistics::new(None))
                .unwrap();
            assert_eq!(id, [a, b][i]);
            view.draw(&mut frame);
            assert!(frame.pixels() == pages[i]);
        }
        assert_eq!(
            text(&fixture.load(&frame, Overrides::default()), &frame)
                .settings()
                .style,
            global
        );
    }
}

#[test]
fn per_book_explicit_overrides_cancel_external_font_and_fallback() {
    assert!(!Overrides::default().any());
    assert!(per_book().any());
    let frame = Frame::new(480, 800, 384000).unwrap();
    let fixture = Fixture::new();
    let global = TextStyle::new(21);
    save_settings(&fixture.0, global, "").unwrap();
    let custom = fixture.0.join("External font.ttf");
    fs::write(&custom, DEFAULT_FONT).unwrap();
    let options = Overrides {
        font: Some(custom.clone()),
        size: Some(28),
        margin: Some(17),
        ..per_book()
    };
    let types = fixture.load(&frame, options);
    let mut reader = text(&types, &frame);
    let book = reader.reader().book_id();
    let record = book_dir(&fixture.0, book);
    for command in [Menu, Down, Down, Left, Back] {
        reader.handle(command, &frame).unwrap();
    }
    assert!(!record.exists());
    reader.handle(Menu, &frame).unwrap();
    assert_eq!(reader.handle(Select, &frame), Ok(Change::Closed));
    let saved = reader.settings().style;
    assert_eq!(
        read_settings(&record),
        Some((saved, Face::File(custom.clone())))
    );
    let other_options = Overrides {
        line_gap: Some(13),
        ..per_book()
    };
    let restarted = fixture.load(&frame, other_options);
    let mut reader = text(&restarted, &frame);
    assert_eq!(
        reader.settings(),
        TypeSettings {
            font: 2,
            style: TextStyle {
                line_gap: 13,
                ..saved
            }
        }
    );
    assert_eq!(restarted.font_name(2), "External font");
    for command in [Menu, Right, Down, Down, Down, Down, Down, Select] {
        reader.handle(command, &frame).unwrap();
    }
    assert_eq!(
        read_settings(&record),
        Some((saved, Face::File(custom.clone())))
    );
    let another = fixture.0.join("Explicit.ttf");
    fs::write(&another, DEFAULT_FONT).unwrap();
    let cli = fixture.load(
        &frame,
        Overrides {
            font: Some(another),
            size: Some(23),
            ..per_book()
        },
    );
    let chosen = text(&cli, &frame).settings();
    assert_eq!(cli.font_name(chosen.font), "Explicit");
    assert_eq!(
        chosen.style,
        TextStyle {
            font_size: 23,
            ..saved
        }
    );
    for missing in [false, true] {
        if missing {
            fs::remove_file(&custom).unwrap();
        } else {
            fs::write(&custom, "bad").unwrap();
        }
        let fallback = fixture.load(&frame, per_book());
        assert_eq!(
            text(&fallback, &frame).settings(),
            TypeSettings {
                font: 0,
                style: saved
            }
        );
    }
    for data in ["bad", "31 9999 5\n", "22 28 3\nrelative.ttf"] {
        fs::write(record.join(FILE), data).unwrap();
        let fallback = fixture.load(&frame, per_book());
        assert_eq!(text(&fallback, &frame).settings().style, global);
    }
    assert_eq!(read_settings(&fixture.0), Some((global, Face::Builtin(0))));
}

#[test]
fn explicit_page_uses_the_book_layout_and_headless_uses_only_flags() {
    let frame = Frame::new(480, 800, 384000).unwrap();
    let fixture = Fixture::new();
    let types = fixture.load(&frame, per_book());
    let mut reader = text(&types, &frame);
    reader.handle(Menu, &frame).unwrap();
    for _ in 0..8 {
        reader.handle(Right, &frame).unwrap();
    }
    assert_eq!(reader.handle(Select, &frame), Ok(Change::Reflow));
    assert_eq!(reader.handle(Right, &frame), Ok(Change::Turned));
    let expected = reader.anchor();
    let reopened = fixture.load(&frame, per_book());
    let (font, style) = reopened.layout();
    let content = include_str!("../../tests/fixtures/the-tide-clock.txt");
    let mut book = TextReader::new(content, font, &frame, style).unwrap();
    let settings = reopened.prepare(&mut book);
    book.try_index_more(1).unwrap();
    assert!(book.try_go_to_page(2).unwrap());
    let explicit = ReaderScreen::with_typography(book, &reopened, settings);
    assert_eq!(explicit.anchor(), expected);
    let headless = Typography::load(&frame, 24, per_book(), None).unwrap();
    let mut exported = text(&headless, &frame);
    assert_eq!(exported.size(), 24);
    exported.handle(Right, &frame).unwrap();
    assert_ne!(exported.anchor(), expected);
}

#[test]
fn failed_book_write_is_session_local_and_does_not_touch_the_global_record() {
    let frame = Frame::new(480, 800, 384000).unwrap();
    let fixture = Fixture::new();
    let global = TextStyle::new(23);
    save_settings(&fixture.0, global, "").unwrap();
    fs::write(
        fixture.0.join("books"),
        b"cannot create a subdirectory here",
    )
    .unwrap();
    let types = fixture.load(&frame, per_book());
    let mut book = text(&types, &frame);
    for command in [Menu, Right, Select] {
        book.handle(command, &frame).unwrap();
    }
    assert_eq!(book.handle(Right, &frame), Ok(Change::Turned));
    assert_eq!(text(&types, &frame).size(), 24);
    assert_eq!(fixture.epub(&types, &frame).settings().style, global);
    assert_eq!(read_settings(&fixture.0), Some((global, Face::Builtin(0))));
    let restarted = fixture.load(&frame, per_book());
    assert_eq!(text(&restarted, &frame).settings().style, global);
}

#[test]
fn bundled_aa_reflows_cancels_and_reopens_the_exact_passage() {
    for (width, height) in [(480, 800), (800, 480)] {
        let mut frame = Frame::with_format(width, height, PixelFormat::Mono1, 48_000).unwrap();
        let fixture = Fixture::new();
        let types = fixture.load(&frame, Overrides::default());
        assert_eq!(types.font_count(), 2);
        assert_eq!(types.font_name(0), "Liberation Serif");
        assert_eq!(types.font_name(1), "Liberation Sans");
        assert!(types.layout().0 == DEFAULT_FONT);
        let mut book = fixture.epub(&types, &frame);
        assert_eq!(book.handle(Right, &frame), Ok(Change::Turned));
        let anchor = book.anchor();
        let mut progress = FileProgressStore::new(fixture.0.join("progress"));
        progress.save(book.reader().book_id(), anchor).unwrap();
        book.render(&mut frame, DEFAULT_FONT).unwrap();
        let serif = frame.pixels().to_vec();

        for key in [Menu, Down, Right] {
            book.handle(key, &frame).unwrap();
        }
        assert_eq!(book.menu_draft().unwrap().0.font, 1);
        assert!(!fixture.0.join(FILE).exists());
        assert_eq!(book.handle(Select, &frame), Ok(Change::Reflow));
        assert_passage(&book, anchor);
        book.render(&mut frame, DEFAULT_FONT).unwrap();
        assert!(frame.pixels() != serif);
        for key in [Menu, Down, Down, Down, Right, Select] {
            book.handle(key, &frame).unwrap();
        }
        let record = || fs::read_to_string(fixture.0.join(FILE)).unwrap();
        assert_eq!(record(), "24 30 7\nbuiltin:sans");
        book.render(&mut frame, DEFAULT_FONT).unwrap();
        let sans = frame.pixels().to_vec();
        for key in [Menu, Down, Left, Down, Right, Back] {
            book.handle(key, &frame).unwrap();
        }
        book.render(&mut frame, DEFAULT_FONT).unwrap();
        assert!(frame.pixels() == sans);
        assert_eq!(record(), "24 30 7\nbuiltin:sans");
        assert_passage(&book, anchor);

        // A user file with the same display name must not shadow the built-in.
        let fonts = fixture.0.join("fonts");
        fs::create_dir(&fonts).unwrap();
        fs::write(fonts.join("Liberation Sans.ttf"), DEFAULT_FONT).unwrap();
        for cold in [false, true] {
            if cold {
                fs::remove_dir_all(fixture.0.join("cache")).unwrap();
            }
            let restarted = fixture.load(&frame, Overrides::default());
            let resumed = fixture.epub(&restarted, &frame);
            assert_eq!(resumed.settings(), book.settings());
            assert_passage(&resumed, anchor);
            resumed.render(&mut frame, DEFAULT_FONT).unwrap();
            assert!(frame.pixels() == sans);
        }
        for key in [Menu, Down, Left, Select] {
            book.handle(key, &frame).unwrap();
        }
        assert_eq!(record(), "24 30 7\nbuiltin:serif");
        assert_passage(&book, anchor);
    }
}

#[test]
fn explicit_builtin_overrides_legacy_paths_and_book_faces_without_writing() {
    let fixture = Fixture::new();
    let frame = Frame::new(480, 800, 384_000).unwrap();
    let custom = fixture.0.join("Outside.ttf");
    fs::write(&custom, DEFAULT_FONT).unwrap();
    let legacy = format!("21 18 4\n{}", custom.display());
    fs::write(fixture.0.join(FILE), &legacy).unwrap();
    let types = fixture.load(&frame, per_book());
    let book = text(&types, &frame);
    assert_eq!(types.font_name(book.settings().font), "Outside");
    let record = book_dir(&fixture.0, book.reader().book_id());
    let style = TextStyle::new(26);
    for (saved, forced) in [("builtin:sans", 0), ("", 1)] {
        save_settings(&record, style, saved).unwrap();
        let before = fs::read(record.join(FILE)).unwrap();
        let options = Overrides {
            builtin: Some(forced),
            ..Default::default()
        };
        assert!(options.any());
        let types = fixture.load(
            &frame,
            Overrides {
                per_book: true,
                ..options
            },
        );
        assert_eq!(types.layout().1.font_size, 21);
        assert!(types.layout().0 == types.font_bytes(forced).unwrap());
        let mut book = text(&types, &frame);
        assert_eq!(
            book.settings(),
            TypeSettings {
                font: forced,
                style
            }
        );
        for key in [Menu, Down, Right, Back] {
            book.handle(key, &frame).unwrap();
        }
        assert_eq!(fs::read(record.join(FILE)).unwrap(), before);
        assert_eq!(fs::read_to_string(fixture.0.join(FILE)).unwrap(), legacy);
        let plain = fixture.load(&frame, per_book());
        assert_eq!(text(&plain, &frame).settings().font, 1 - forced);
    }
}

#[test]
fn headless_builtin_matches_explicit_font_and_rejects_invalid_choices() {
    let frame = Frame::new(480, 800, 384_000).unwrap();
    let load = |builtin, font| {
        Typography::load(
            &frame,
            24,
            Overrides {
                builtin,
                font,
                ..Default::default()
            },
            None,
        )
    };
    let sans = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/sinopia-fonts/fonts/LiberationSans-Regular.ttf");
    let default = load(None, None).unwrap();
    let serif = load(Some(0), None).unwrap();
    let builtin = load(Some(1), None).unwrap();
    let file = load(None, Some(sans.clone())).unwrap();
    assert!(default.layout().0 == DEFAULT_FONT);
    assert!(default.layout() == serif.layout());
    assert!(builtin.layout() == file.layout());
    assert!(builtin.layout().0 != DEFAULT_FONT);
    assert!(load(Some(2), None).is_err());
    assert!(load(Some(0), Some(sans)).is_err());
    assert!(builtin.font_bytes(usize::MAX).is_none());
}

#[test]
fn unknown_saved_face_and_invalid_draft_keep_the_last_readable_layout() {
    let fixture = Fixture::new();
    let frame = Frame::new(480, 800, 384_000).unwrap();
    let fonts = fixture.0.join("fonts");
    fs::create_dir(&fonts).unwrap();
    let invalid = fonts.join("broken.ttf");
    fs::write(&invalid, "not a font").unwrap();
    let record = "28 17 4\nbuiltin:future";
    fs::write(fixture.0.join(FILE), record).unwrap();
    let types = fixture.load(&frame, Overrides::default());
    let mut book = text(&types, &frame);
    assert_eq!(book.settings().font, 0);
    assert_eq!(book.size(), 28);
    let anchor = book.anchor();
    for key in [Menu, Down, Left] {
        book.handle(key, &frame).unwrap();
    }
    assert_eq!(book.menu_draft().unwrap().0.font, 2);
    assert_eq!(book.handle(Select, &frame), Ok(Change::Redraw));
    assert!(book.menu_open());
    assert_eq!(book.settings().font, 0);
    assert_passage(&book, anchor);
    assert_eq!(fs::read_to_string(fixture.0.join(FILE)).unwrap(), record);
    assert!(
        Typography::load(
            &frame,
            24,
            Overrides {
                font: Some(invalid),
                ..Default::default()
            },
            None
        )
        .is_err()
    );
    book.handle(Left, &frame).unwrap();
    assert_eq!(book.handle(Select, &frame), Ok(Change::Reflow));
    assert_eq!(book.settings().font, 1);
    assert_passage(&book, anchor);
}

#[test]
fn advanced_defaults_override_restart_and_reset_preserve_the_anchor() {
    let mut frame = Frame::new(480, 800, 384_000).unwrap();
    let fixture = Fixture::new();
    let types = fixture.load(&frame, Overrides::default());
    let mut book = fixture.epub(&types, &frame);
    assert_eq!(book.handle(Right, &frame), Ok(Change::Turned));
    let anchor = book.anchor();
    let id = book.reader().book_id();
    FileProgressStore::new(fixture.0.join("progress"))
        .save(id, anchor)
        .unwrap();
    let mut panel = Advanced::open(&types, &book);
    panel.draw(&mut frame, &book);
    for _ in 0..9 {
        panel.command(Down, &mut book, &frame);
        panel.command(Right, &mut book, &frame);
    }
    assert_eq!(panel.command(Select, &mut book, &frame), Change::Reflow);
    let layout = book.reader().layout_options();
    assert_eq!(
        [layout.left, layout.right, layout.top, layout.bottom],
        [Some(31); 4]
    );
    assert_eq!((layout.paragraph_gap, layout.indent), (1, 1));
    assert!(layout.hyphenate && layout.bold && book.reader().justified());
    assert_passage(&book, anchor);

    let types = fixture.load(&frame, Overrides::default());
    let mut book = fixture.epub(&types, &frame);
    assert_eq!(book.reader().layout_options(), layout);
    assert!(book.reader().justified());
    let mut panel = Advanced::open(&types, &book);
    for action in [Right, Down, Right] {
        panel.command(action, &mut book, &frame);
    }
    assert_eq!(panel.command(Select, &mut book, &frame), Change::Reflow);
    assert_eq!(book.reader().layout_options().left, Some(32));
    for action in [Menu, Right, Down, Right, Select] {
        book.handle(action, &frame).unwrap();
    }
    assert_passage(&book, anchor);
    assert_eq!(book.settings().font, 1);
    let types = fixture.load(&frame, Overrides::default());
    let mut book = fixture.epub(&types, &frame);
    assert_eq!((book.size(), book.settings().font), (25, 1));
    assert_eq!(book.reader().layout_options().left, Some(32));
    assert_passage(&book, anchor);
    let other = text(&types, &frame);
    assert_eq!((other.size(), other.settings().font), (24, 0));
    assert_eq!(other.reader().layout_options(), layout);
    let retina = Frame::new(960, 1600, 1_536_000).unwrap();
    assert!(book.resize(&retina, 200).unwrap());
    assert_eq!(book.reader().layout_options().left, Some(64));
    assert_eq!(book.reader().layout_options().paragraph_gap, 2);
    assert!(book.resize(&frame, 100).unwrap());
    assert_passage(&book, anchor);

    let mut panel = Advanced::open(&types, &book);
    for _ in 0..10 {
        panel.command(Down, &mut book, &frame);
    }
    assert_eq!(panel.command(Select, &mut book, &frame), Change::Redraw);
    assert_eq!(panel.command(Select, &mut book, &frame), Change::Reflow);
    assert_passage(&book, anchor);
    assert_eq!(book.reader().layout_options(), layout);
    assert_eq!(book.settings(), other.settings());
    let types = fixture.load(&frame, Overrides::default());
    let book = fixture.epub(&types, &frame);
    assert_eq!(book.reader().layout_options(), layout);
    assert_eq!(book.settings(), other.settings());
    assert_passage(&book, anchor);
}

#[test]
fn advanced_cli_zero_cancel_invalid_layout_and_failed_write_are_isolated() {
    let frame = Frame::new(480, 800, 384_000).unwrap();
    let fixture = Fixture::new();
    let layout = Layout {
        values: sinopia_core::LayoutOptions {
            indent: 12,
            paragraph_gap: 6,
            top: Some(15),
            bold: true,
            ..Default::default()
        },
        justified: true,
    };
    layout.save(&fixture.0, None).unwrap();
    let cli = Overrides {
        paragraph_gap_set: true,
        indent_set: true,
        margin: Some(18),
        ..Default::default()
    };
    let types = fixture.load(&frame, cli);
    let mut book = text(&types, &frame);
    let active = book.reader().layout_options();
    assert!(active.bold && book.reader().justified());
    assert_eq!(
        (active.indent, active.paragraph_gap, active.top),
        (0, 0, None)
    );
    let mut panel = Advanced::open(&types, &book);
    panel.command(Down, &mut book, &frame);
    panel.command(Right, &mut book, &frame);
    assert_eq!(panel.command(Back, &mut book, &frame), Change::Closed);
    assert_eq!(book.reader().layout_options(), active);
    let staged = fixture
        .0
        .join(format!(".{}-{}.tmp", layout::RECORD, std::process::id()));
    fs::write(staged, b"interrupted").unwrap();
    assert_eq!(panel.command(Select, &mut book, &frame), Change::Redraw);
    assert_eq!(book.reader().layout_options(), active);
    assert_eq!(Layout::load(&fixture.0).unwrap().0, layout);
    let bad = Layout {
        values: sinopia_core::LayoutOptions {
            left: Some(600),
            ..layout.values
        },
        ..layout
    };
    fs::write(
        fixture.0.join(layout::RECORD),
        "600 - - - 6 12 true false true",
    )
    .unwrap();
    let types = fixture.load(&frame, Overrides::default());
    let mut book = text(&types, &frame);
    assert_eq!(book.reader().layout_options(), Default::default());
    let mut panel = Advanced::open(&types, &book);
    assert_eq!(panel.command(Select, &mut book, &frame), Change::Redraw);
    assert_ne!(book.reader().layout_options(), bad.values);
    let headless = Typography::load(&frame, 24, Overrides::default(), None).unwrap();
    assert_eq!(
        text(&headless, &frame).reader().layout_options(),
        Default::default()
    );
}

#[test]
fn pointer_targets_match_visible_advanced_rows_at_both_scales() {
    use sinopia_core::touch::Gesture;
    // Physical centers of Weight + and Apply. The first two keep the
    // compact dialog. The default portrait window puts the inspector below.
    for (w, h, scale, weight, apply) in [
        (
            800,
            480,
            100,
            Gesture::Tap(540, 282),
            Gesture::Tap(400, 394),
        ),
        (
            960,
            1600,
            200,
            Gesture::Tap(800, 896),
            Gesture::Tap(480, 1152),
        ),
        (
            1280,
            1720,
            200,
            Gesture::Tap(952, 1238),
            Gesture::Tap(850, 1568),
        ),
    ] {
        let mut frame = Frame::with_format(w, h, PixelFormat::Mono1, usize::MAX).unwrap();
        let fixture = Fixture::new();
        let types = fixture.load(&frame, Overrides::default());
        let (font, style) = types.layout_scaled(scale);
        let mut book = types.screen_scaled(
            TextReader::new("A short paragraph.", font, &frame, style).unwrap(),
            scale,
        );
        let mut panel = Advanced::open(&types, &book);
        panel.draw(&mut frame, &book);
        assert_eq!(
            panel.touch(Gesture::Tap(0, 0), &mut book, &frame),
            Change::None
        );
        assert_eq!(panel.touch(weight, &mut book, &frame), Change::Redraw);
        assert_eq!(panel.touch(apply, &mut book, &frame), Change::Reflow);
        assert!(book.reader().layout_options().bold);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn native_fallback_renders_distinct_cjk_and_shaped_rtl_without_moving_the_page() {
    use sinopia_core::View;
    let mut frame = Frame::new(800, 480, 384000).unwrap();
    let fixture = Fixture::new();
    let types = fixture.load(&frame, Overrides::default());
    let (font, style) = types.layout();
    let mut paint = |text: &str, native: bool| {
        let mut reader = TextReader::new(text, font, &frame, style).unwrap();
        let original = reader.page_range();
        if native {
            reader = types.configure(reader).unwrap();
        }
        reader.render(&mut frame);
        assert_eq!(reader.page_range(), original);
        frame.pixels().to_vec()
    };
    let water = paint("Water 水", true);
    assert!(water != paint("Water 山", true));
    assert!(water != paint("Water 水", false));
    assert!(paint("Αθήνα and café", true) == paint("Αθήνα and café", false));
    for script in ["العربية", "हिन्दी", "日本語"] {
        let raster = paint(script, true);
        assert!(raster.iter().filter(|&&v| v < 160).count() > 20);
        assert!(raster != paint(script, false));
    }

    let label = "At אבג";
    let reader = types
        .configure(TextReader::new(label, font, &frame, style).unwrap())
        .unwrap();
    let mut boxes = Vec::new();
    for byte in [3, 5, 7] {
        reader.highlight_rects(byte..byte + 2, |x, y| {
            assert!(x.start < x.end);
            let col = (x.start + x.end) / 2;
            assert_eq!(reader.page_byte_at(col as u16, y.start as u16), Some(byte));
            boxes.push(col);
        });
    }
    assert_eq!(boxes.len(), 3);
    assert!(boxes.windows(2).all(|pair| pair[0] > pair[1]), "{boxes:?}");
}
