use super::*;
use sinopia_core::{
    PixelFormat, ProgressStore, Publication, ReadingPosition,
    controls::{Change, Command::*, ReaderScreen},
};
use sinopia_storage::{FileCache, FileProgressStore};
use std::time::SystemTime;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("sinopia-aa-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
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
            font_size: 25,
            margin: 29,
            line_gap: 7,
        };
        let anchor = {
            let typography = fixture.load(&frame, Overrides::default());
            assert_eq!(typography.font_count(), 2);
            assert_eq!(typography.font_name(1), "Reader Serif");
            let mut screen = fixture.epub(&typography, &frame);
            assert_eq!(screen.handle(Right, &frame), Ok(Change::Turned));
            let anchor = screen.anchor();
            assert!(anchor.byte_offset > 0);
            FileProgressStore::new(fixture.0.join("progress"))
                .save(screen.reader().book_id(), anchor)
                .unwrap();
            screen.render(&mut frame, DEFAULT_FONT).unwrap();
            let page = frame.pixels().to_vec();
            for command in [Menu, Right, Down, Right, Down, Left, Down, Right, Down] {
                screen.handle(command, &frame).unwrap();
            }
            screen.render(&mut frame, DEFAULT_FONT).unwrap();
            assert_ne!(frame.pixels(), page);
            assert_eq!(frame.pixels().len(), 48000);
            assert!(!fixture.0.join(FILE).exists());
            assert_eq!(screen.handle(Select, &frame), Ok(Change::Reflow));
            assert_eq!(screen.settings(), TypeSettings { font: 1, style });
            assert_eq!(
                read_settings(&fixture.0),
                Some((style, Some(custom.clone())))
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
            assert_eq!(screen.settings(), TypeSettings { font: 2, style });
            assert_passage(&screen, anchor);
            for command in [Menu, Left, Down, Left, Back] {
                screen.handle(command, &frame).unwrap();
            }
            assert_eq!(
                read_settings(&fixture.0),
                Some((style, Some(custom.clone())))
            );
            assert_eq!(screen.settings(), TypeSettings { font: 2, style });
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
    save_settings(&fixture.0, saved, None).unwrap();
    let overrides = Overrides {
        per_book: false,
        font: Some(custom.clone()),
        size: Some(26),
        line_gap: Some(0),
        margin: None,
    };
    let typography = fixture.load(&frame, overrides);
    let mut screen = text(&typography, &frame);
    let style = TextStyle {
        font_size: 26,
        margin: 18,
        line_gap: 0,
    };
    assert_eq!(screen.settings(), TypeSettings { font: 1, style });
    screen.handle(Menu, &frame).unwrap();
    screen.handle(Back, &frame).unwrap();
    assert_eq!(read_settings(&fixture.0), Some((saved, None)));
    screen.handle(Menu, &frame).unwrap();
    assert_eq!(screen.handle(Select, &frame), Ok(Change::Closed));
    assert_eq!(read_settings(&fixture.0), Some((style, Some(custom))));
    let reopened = fixture.load(&frame, Overrides::default());
    let mut next = text(&reopened, &frame);
    assert_eq!(next.settings(), screen.settings());
    for command in [Menu, Down, Left, Select] {
        next.handle(command, &frame).unwrap();
    }
    assert_eq!(read_settings(&fixture.0), Some((style, None)));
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
    save_settings(&fixture.0, TextStyle::new(25), Some(&invalid)).unwrap();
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
        save_settings(&fixture.0, global, None).unwrap();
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
            for command in [Menu, step, step, Down, Down, step, Down, step] {
                view.command(command, &frame);
            }
            assert_eq!(view.command(Select, &frame), Change::Reflow);
            assert_eq!(progress().load(id).unwrap(), Some(saved));
            assert_eq!(types.layout().1, global);
            view.draw(&mut frame);
            pages.push(frame.pixels().to_vec());
        }
        assert_eq!(read_settings(&fixture.0), Some((global, None)));
        for (id, size, margin, line_gap) in [(a, 26, 31, 7), (b, 22, 29, 5)] {
            let style = TextStyle {
                font_size: size,
                margin,
                line_gap,
            };
            assert_eq!(
                read_settings(&book_dir(&fixture.0, id)),
                Some((style, None))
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
    save_settings(&fixture.0, global, None).unwrap();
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
    assert_eq!(read_settings(&record), Some((saved, Some(custom.clone()))));
    let other_options = Overrides {
        line_gap: Some(13),
        ..per_book()
    };
    let restarted = fixture.load(&frame, other_options);
    let mut reader = text(&restarted, &frame);
    assert_eq!(
        reader.settings(),
        TypeSettings {
            font: 1,
            style: TextStyle {
                line_gap: 13,
                ..saved
            }
        }
    );
    assert_eq!(restarted.font_name(1), "External font");
    for command in [Menu, Right, Down, Down, Down, Down, Down, Select] {
        reader.handle(command, &frame).unwrap();
    }
    assert_eq!(read_settings(&record), Some((saved, Some(custom.clone()))));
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
    assert_eq!(read_settings(&fixture.0), Some((global, None)));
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
    save_settings(&fixture.0, global, None).unwrap();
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
    assert_eq!(read_settings(&fixture.0), Some((global, None)));
    let restarted = fixture.load(&frame, per_book());
    assert_eq!(text(&restarted, &frame).settings().style, global);
}
