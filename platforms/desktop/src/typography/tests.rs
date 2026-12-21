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
