//! Local contents navigation from a suspended, acknowledged X4 book.
#![cfg(feature = "sdcard")]

#[path = "support/card.rs"]
mod card;

use card::{Card, EPUB, another_epub, rewrite_epub};
use sinopia_core::{
    Display, Frame, Input, Publication, ReadingPosition, TextStyle, controls::TypeSettings,
};
use sinopia_esp32::{
    checksum,
    sdcard::Session,
    waveshare::{Button, render_screen},
    x4::App,
};
use sinopia_reader::Limits;
use sinopia_storage::record;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const BOOK: &str = "clock.epub";
const NEXT: Button = Button::Page(Input::Next);

fn start(index: u32) -> ReadingPosition {
    ReadingPosition {
        chapter: Some(index),
        byte_offset: 0,
    }
}

fn fixture() -> (Card, Frame, PathBuf) {
    let card = Card::new();
    fs::write(card.0.join(BOOK), EPUB).unwrap();
    let id = Publication::open(EPUB).unwrap().book_id();
    let root = card.0.join("Sinopia");
    fs::create_dir_all(root.join("sizes")).unwrap();
    fs::write(root.join(format!("sizes/{id}.txt")), "40").unwrap();
    let settings = TypeSettings {
        font: 1,
        style: TextStyle {
            font_size: 40,
            margin: 33,
            line_gap: 9,
        },
    };
    sinopia_device::typography::save(&root, id, settings).unwrap();
    let frame = Limits::embedded().frame(480, 800).unwrap();
    (card, frame, root.join(format!("{id}.position")))
}

#[derive(Default)]
struct Panel<'a> {
    frames: Vec<u32>,
    watch: Option<(&'a Path, ReadingPosition)>,
    replace: Option<(&'a Path, &'a Path)>,
    reject: bool,
}

impl Display for Panel<'_> {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        if let Some((path, previous)) = self.watch {
            assert_eq!(fs::read_to_string(path)?, record::encode(previous));
        }
        assert_eq!(frame.pixels().len(), 48_000);
        self.frames.push(checksum(frame));
        if let Some((source, target)) = self.replace.take() {
            fs::rename(source, target)?;
        }
        if self.reject {
            return Err(io::Error::other("refresh rejected"));
        }
        Ok(())
    }
}

fn open<'a>(card: &'a Card, frame: &mut Frame) -> Session<'a> {
    let mut session = card.open(frame);
    assert!(session.path().is_some());
    render_screen(session.screen(), frame).unwrap();
    Panel::default().present(frame).unwrap();
    session.presented();
    session
}

#[test]
fn acknowledged_jump_preserves_layout_and_restarts_without_a_turn() {
    let (card, mut frame, save) = fixture();
    let mut session = open(&card, &mut frame);
    let settings = session.screen().settings();
    assert_eq!((settings.font, settings.style.font_size), (1, 40));
    session
        .press(&mut frame, &mut Panel::default(), NEXT)
        .unwrap();
    let old = session.displayed().unwrap();
    let buffer = frame.pixels().as_ptr();
    session.suspend_reading();
    let before = session.tools().totals();
    let mut panel = Panel {
        watch: Some((&save, old)),
        ..Panel::default()
    };
    session.jump_chapter(&mut frame, &mut panel, 2).unwrap();
    let page = checksum(&frame);
    assert_eq!(frame.pixels().as_ptr(), buffer);
    assert_eq!(panel.frames, [page]);
    assert_eq!(session.displayed(), Some(start(2)));
    assert!(session.reader().page_text().contains("The Other Key"));
    assert_eq!(session.screen().settings(), settings);
    assert_eq!(session.tools().totals(), before);
    assert_eq!(fs::read_to_string(&save).unwrap(), record::encode(start(2)));
    assert_eq!(
        fs::read_to_string(save.with_extension("bak")).unwrap(),
        record::encode(old)
    );
    drop(session);

    let mut app = App::open(&card.0, frame).unwrap();
    app.start(&mut Panel::default()).unwrap();
    assert_eq!(app.session().displayed(), Some(start(2)));
    assert_eq!(app.session().screen().settings(), settings);
    assert_eq!(checksum(app.frame()), page);
}

#[test]
fn selecting_current_chapter_rewinds_once_and_repaints_without_rewriting() {
    let (card, mut frame, save) = fixture();
    let mut session = open(&card, &mut frame);
    let mut panel = Panel::default();
    let first = checksum(&frame);
    session.suspend_reading();
    session.jump_chapter(&mut frame, &mut panel, 0).unwrap();
    assert_eq!(panel.frames, [first]);
    assert!(!save.exists());
    session.press(&mut frame, &mut panel, NEXT).unwrap();
    let second = session.displayed().unwrap();
    assert_eq!(second.chapter, Some(0));
    assert!(second.byte_offset > 0);
    for _ in 0..2 {
        session.suspend_reading();
        session.jump_chapter(&mut frame, &mut panel, 0).unwrap();
        assert_eq!(session.displayed(), Some(start(0)));
        assert_eq!(checksum(&frame), first);
        assert_eq!(session.tools().totals().turns, 1);
        assert_eq!(fs::read_to_string(&save).unwrap(), record::encode(start(0)));
        assert_eq!(
            fs::read_to_string(save.with_extension("bak")).unwrap(),
            record::encode(second)
        );
    }
}

#[test]
fn reject_or_failed_commit_keeps_the_last_page_suspended_and_retryable() {
    let (card, mut frame, save) = fixture();
    let mut session = open(&card, &mut frame);
    session
        .press(&mut frame, &mut Panel::default(), NEXT)
        .unwrap();
    let old = session.displayed().unwrap();
    let page = checksum(&frame);
    session.suspend_reading();
    let before = session.tools().totals();
    for reject in [true, false] {
        let staged = save.with_extension("new");
        if !reject {
            fs::create_dir(&staged).unwrap();
        }
        let mut panel = Panel {
            watch: Some((&save, old)),
            reject,
            ..Panel::default()
        };
        assert!(session.jump_chapter(&mut frame, &mut panel, 2).is_err());
        assert_ne!(panel.frames[0], page);
        if reject {
            assert_eq!(panel.frames.len(), 1);
        } else {
            assert_eq!(panel.frames[1..], [page]);
            fs::remove_dir(staged).unwrap();
        }
        assert_eq!(checksum(&frame), page);
        assert_eq!(session.displayed(), Some(old));
        assert_eq!(session.screen().anchor(), old);
        assert_eq!(session.tools().totals(), before);
        session.checkpoint().unwrap();
        assert_eq!(fs::read_to_string(&save).unwrap(), record::encode(old));
        assert!(!save.with_extension("bak").exists());
    }
    session
        .jump_chapter(&mut frame, &mut Panel::default(), 2)
        .unwrap();
    assert_eq!(session.displayed(), Some(start(2)));
}

#[test]
fn changed_epub_during_refresh_rolls_back_and_cannot_be_retried_as_the_old_book() {
    let (card, mut frame, save) = fixture();
    let book = card.0.join(BOOK);
    let replacement = card.0.join("replacement");
    another_epub(&book, &replacement);
    let mut session = open(&card, &mut frame);
    let page = checksum(&frame);
    let mut panel = Panel {
        replace: Some((&replacement, &book)),
        ..Panel::default()
    };
    session.suspend_reading();
    assert!(session.jump_chapter(&mut frame, &mut panel, 1).is_err());
    assert_eq!(panel.frames.len(), 2);
    assert_ne!(panel.frames[0], page);
    assert_eq!(panel.frames[1], page);
    assert!(session.jump_chapter(&mut frame, &mut panel, 1).is_err());
    assert_eq!(panel.frames.len(), 2);
    assert_eq!(session.displayed(), Some(start(0)));
    assert!(!save.exists());
}

#[test]
fn invalid_and_unreadable_chapters_fail_before_refresh() {
    let (card, mut frame, _) = fixture();
    let book = card.0.join(BOOK);
    let broken = card.0.join("broken");
    rewrite_epub(
        &book,
        &broken,
        "Her father opened",
        "</bad>Her father opened",
    );
    fs::rename(broken, book).unwrap();
    let mut session = open(&card, &mut frame);
    let page = checksum(&frame);
    let mut panel = Panel::default();
    assert!(session.jump_chapter(&mut frame, &mut panel, 1).is_err()); // still reading
    session.suspend_reading();
    for index in [2, 3, usize::MAX] {
        assert!(session.jump_chapter(&mut frame, &mut panel, index).is_err());
    }
    assert!(panel.frames.is_empty());
    assert_eq!(checksum(&frame), page);
    assert_eq!(session.displayed(), Some(start(0)));
    assert_eq!(session.tools().totals().turns, 0);
    assert!(
        !card
            .0
            .join(format!("Sinopia/{}.position", session.reader().book_id()))
            .exists()
    );
}

#[test]
fn newer_position_written_during_refresh_survives_rollback_and_retry() {
    let (card, mut frame, save) = fixture();
    let mut session = open(&card, &mut frame);
    let page = checksum(&frame);
    let changed = card.0.join("changed");
    let newer = record::encode(start(2));
    fs::write(&changed, &newer).unwrap();
    let mut panel = Panel {
        replace: Some((&changed, &save)),
        ..Panel::default()
    };
    session.suspend_reading();
    for _ in 0..2 {
        assert!(session.jump_chapter(&mut frame, &mut panel, 1).is_err());
        assert_eq!(panel.frames.len(), 2);
        assert_eq!(panel.frames[1], page);
        assert_eq!(session.displayed(), Some(start(0)));
        assert_eq!(fs::read_to_string(&save).unwrap(), newer);
        assert!(!save.with_extension("bak").exists());
    }
}

#[test]
fn grouped_contents_opens_the_current_part_and_only_chapter_selection_writes() {
    use sinopia_core::touch::Gesture;
    use sinopia_esp32::x4::{
        Event,
        daily::{Host, Input as EventInput, Reader},
    };
    struct Offline;
    impl Host for Offline {
        fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
            Ok(())
        }
        fn battery(&mut self) -> Option<(u8, bool)> {
            None
        }
    }
    let card = Card::new();
    let source = card.0.join("original");
    fs::write(&source, EPUB).unwrap();
    let list = r#"<li><a href="../text/part%201.xhtml">The Harbour Bell</a></li><li><a href="../text/part%202.xhtml">The Green Buoy</a></li>"#;
    rewrite_epub(
        &source,
        &card.0.join(BOOK),
        list,
        &format!("<li><span>Part one</span><ol>{list}</ol></li>"),
    );
    let mut panel = Panel::default();
    let mut reader = Reader::open(&card.0, &mut Offline).unwrap();
    reader.start(&mut panel).unwrap();
    let select = EventInput::Reader(Event::Button(Button::Middle));
    let tap = |x, y| EventInput::Reader(Event::Touch(Gesture::Tap(x, y)));
    for event in [select, select, select, select] {
        assert!(!reader.step(&mut panel, event, &mut Offline).unwrap());
    }
    let session = reader.app().session();
    assert_eq!(session.reader().chapter_part(0), Some((0, "Part one")));
    assert_eq!(session.reader().chapter_part(2), None);
    let before = session.displayed();
    let path = card
        .0
        .join(format!("Sinopia/{}.position", session.reader().book_id()));
    let save = fs::read(&path).ok();
    let expanded = *panel.frames.last().unwrap();
    reader
        .step(&mut panel, tap(140, 134), &mut Offline)
        .unwrap();
    assert_ne!(*panel.frames.last().unwrap(), expanded);
    reader.step(&mut panel, select, &mut Offline).unwrap();
    assert_eq!(reader.app().session().displayed(), before);
    assert_eq!(fs::read(&path).ok(), save);
    reader
        .step(&mut panel, tap(130, 286), &mut Offline)
        .unwrap();
    assert_eq!(reader.app().session().displayed(), Some(start(1)));
    assert!(reader.reading());
    for event in [select, tap(420, 340)] {
        reader.step(&mut panel, event, &mut Offline).unwrap();
    }
    assert_eq!(reader.app().session().displayed(), Some(start(2)));
    assert_eq!(reader.app().session().tools().totals().turns, 0);
}
