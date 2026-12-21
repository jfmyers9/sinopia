//! A reviewed source byte must survive the full Aa menu, even within a page.
use super::{BOOK, FONT, Fake, REMOTE, TARGET, book_id, check_passage, record, simulated_capture};
use sinopia_core::{
    Frame, ProgressStore, Publication, TextReader, TextStyle,
    controls::{Change, Command::*, ReaderScreen, TypeSettings},
};
use sinopia_device::typography::{Fonts, SANS};
use sinopia_kosync::{Error, RestoreError, Service};
use sinopia_reader::Limits;
use sinopia_storage::FileProgressStore;
use std::{fs, path::Path, rc::Rc};

static FONTS: Fonts<'static> = Fonts(FONT);

fn open(dir: &Path, frame: &Frame, settings: TypeSettings) -> ReaderScreen<'static> {
    let book = Publication::open(BOOK).unwrap();
    let saved = book
        .saved_position(&mut FileProgressStore::new(dir))
        .unwrap()
        .unwrap();
    // Use the expected bundled face independently of the menu's font lookup.
    let font = [FONT, SANS][settings.font];
    let reader =
        TextReader::from_publication(Rc::new(book), 0, font, frame, settings.style).unwrap();
    let mut screen = ReaderScreen::with_typography(reader, &FONTS, settings);
    assert!(screen.restore(saved).unwrap());
    screen
}

fn reflow(screen: &mut ReaderScreen<'_>, frame: &mut Frame) -> Vec<u8> {
    let expected = TypeSettings {
        font: 1,
        style: TextStyle {
            font_size: 24,
            margin: 31,
            line_gap: 7,
        },
    };
    let original = screen.settings();
    screen.render(frame, FONT).unwrap();
    let mut pixels = frame.pixels().to_vec();
    assert_eq!(screen.handle(Menu, frame).unwrap(), Change::Opened);
    for command in [Down, Right, Down, Right, Down, Right] {
        assert_eq!(screen.handle(command, frame).unwrap(), Change::Redraw);
    }
    assert_eq!(screen.menu_draft(), Some((expected, 3)));
    assert_eq!(screen.settings(), original);
    assert_eq!(screen.handle(Select, frame).unwrap(), Change::Reflow);
    assert_eq!(screen.settings(), expected);
    check_passage(screen, TARGET, "sea went missing");
    assert!(screen.reader().position().byte_offset < TARGET.byte_offset);
    screen.render(frame, FONT).unwrap();
    assert!(frame.pixels() != pixels);
    pixels.copy_from_slice(frame.pixels());

    // Cancel a draft switching back to Serif. The applied layout must survive.
    for command in [Menu, Down, Left] {
        screen.handle(command, frame).unwrap();
    }
    assert_eq!(screen.menu_draft().unwrap().0.font, 0);
    assert_eq!(screen.handle(Back, frame).unwrap(), Change::Closed);
    assert_eq!(screen.settings(), expected);
    check_passage(screen, TARGET, "sea went missing");
    screen.render(frame, FONT).unwrap();
    assert!(frame.pixels() == pixels);
    pixels
}

enum Action {
    Undo,
    JumpWithinPage,
    SaveTurn,
}

fn trace(dir: &Path, service: Service, frame: &mut Frame, action: Action) {
    let (local, map) = simulated_capture();
    let mut store = FileProgressStore::new(dir);
    let id = book_id();
    store.save(id, local.position).unwrap();
    let undo = {
        let mut fake = Fake::default();
        let mut client = fake.client(service, [record(REMOTE, 110), record(REMOTE, 110)]);
        let preview = client.pull(&local, &map).unwrap();
        let undo = preview
            .apply_remote(&local, id, BOOK, &mut store)
            .unwrap()
            .unwrap();
        assert_eq!(fake.methods(), ["GET", "GET"]);
        undo
    };

    let serif = TypeSettings {
        font: 0,
        style: TextStyle::new(24),
    };
    let mut screen = open(dir, frame, serif);
    check_passage(&screen, TARGET, "sea went missing");
    let applied = reflow(&mut screen, frame);
    let sans = screen.settings();
    assert_eq!(store.load(id).unwrap(), Some(TARGET));
    drop(screen);

    // Recreate the layout from the applied settings and the on-disk anchor.
    let mut screen = open(dir, frame, sans);
    check_passage(&screen, TARGET, "sea went missing");
    screen.render(frame, FONT).unwrap();
    assert!(frame.pixels() == applied);
    drop(applied);
    match action {
        Action::Undo => {
            undo.undo(screen.anchor(), BOOK, &mut store).unwrap();
            drop(screen);
            check_passage(
                &open(dir, frame, sans),
                local.position,
                "need the other key",
            );
        }
        Action::JumpWithinPage => {
            // A different live byte on the very same page invalidates undo.
            let start = screen.reader().position();
            assert!(start.byte_offset < TARGET.byte_offset);
            assert!(screen.restore(start).unwrap());
            assert_eq!(screen.anchor(), start);
            assert!(matches!(
                undo.undo(screen.anchor(), BOOK, &mut store),
                Err(RestoreError::Review(Error::Changed))
            ));
            assert_eq!(store.load(id).unwrap(), Some(TARGET));
        }
        Action::SaveTurn => {
            // A queued undo sees the old screen but must still check the save.
            let cached = screen.anchor();
            assert_eq!(screen.handle(Right, frame).unwrap(), Change::Turned);
            let turned = screen.anchor();
            assert_ne!(turned, cached);
            store.save(id, turned).unwrap();
            drop(screen);
            assert!(matches!(
                undo.undo(cached, BOOK, &mut store),
                Err(RestoreError::Review(Error::Changed))
            ));
            assert_eq!(open(dir, frame, sans).anchor(), turned);
        }
    }
}

#[test]
fn reviewed_anchor_survives_face_margin_and_gap_changes() {
    let dir = std::env::temp_dir().join(format!("sinopia-sync-type-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for (width, height) in [(480, 800), (800, 480)] {
        let mut frame = Limits::embedded().frame(width, height).unwrap();
        for service in [Service::KoSync, Service::BookOrbit] {
            for action in [Action::Undo, Action::JumpWithinPage, Action::SaveTurn] {
                trace(&dir, service, &mut frame, action);
            }
        }
    }
    fs::remove_file(dir.join(format!("{}.position", book_id()))).unwrap();
    fs::remove_dir(dir).unwrap();
}
