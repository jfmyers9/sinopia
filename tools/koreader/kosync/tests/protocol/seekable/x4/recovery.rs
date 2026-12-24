//! The reader and manual review take turns as the sole FAT writer.
use super::{
    Button, Card, Error, Event, Fake, FileProgressStore, Input, Mount, Panel, ProgressStore,
    REMOTE, RestoreError, SHELF_LABELS, Sender, Service, TARGET, boot, check_restart, confirm,
    limits, record, save_second_book, snapshot,
};
use sinopia_kosync::{Client, Request, Response, TransportError};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::{Path, PathBuf},
    time::SystemTime,
};

// Only the tiny synthetic card is walked. Include empty directories and
// modification times so an unexpected rewrite of identical bytes is visible.
type Files = BTreeMap<PathBuf, (SystemTime, Option<Vec<u8>>)>;
fn outside_state(root: &Path) -> Files {
    fn visit(dir: &Path, state: &Path, files: &mut Files) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path == state {
                continue;
            }
            let meta = path.symlink_metadata().unwrap();
            let bytes = if meta.is_dir() {
                visit(&path, state, files);
                None
            } else {
                assert!(meta.is_file());
                Some(fs::read(&path).unwrap())
            };
            files.insert(path, (meta.modified().unwrap(), bytes));
        }
    }
    let mut files = Files::new();
    visit(root, &root.join("Sinopia"), &mut files);
    files
}

fn seed_crosspoint(root: &Path) -> Files {
    let crosspoint = root.join(".crosspoint");
    fs::create_dir_all(crosspoint.join("books")).unwrap();
    fs::write(crosspoint.join("settings.json"), br#"{"fontSize":3}"#).unwrap();
    fs::write(crosspoint.join("books/clock.bin"), [0, 0xff, 54, 0]).unwrap();
    outside_state(root)
}

// Let an ordinary reader turn commit during the confirmation GET, after
// the user has approved the menu and the caller has checked the local save.
struct DuringConfirmation<F> {
    gets: usize,
    turn: F,
}

impl<F: FnMut()> Sender for DuringConfirmation<F> {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        assert_eq!(request.method, "GET");
        self.gets += 1;
        match self.gets {
            1 => (),
            2 => (self.turn)(),
            _ => panic!("unexpected retry"),
        }
        record(REMOTE, 110)
    }
}

#[test]
fn recovered_save_and_turn_during_confirmation() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let mount = Mount::new("recovery");
        let root = &mount.0;
        let before = seed_crosspoint(root);
        save_second_book(root);

        let card = Card::new(File::open(root.join("Books/B.epub")).unwrap());
        let mut store = FileProgressStore::on_fat(root.join("Sinopia"));
        let (id, local) = snapshot(&card, &store);
        let primary = root.join(format!("Sinopia/{id}.position"));
        let backup = primary.with_extension("bak");
        let staged = primary.with_extension("new");

        // Interruption between renames. The next chapter is staged but
        // unpublished. Both App and manual review must recover the old word.
        fs::write(&staged, b"2:2:0").unwrap();
        fs::remove_file(&backup).unwrap();
        fs::rename(&primary, &backup).unwrap();
        check_restart(root, id);
        let (recovered_id, recovered) = snapshot(&card, &store);
        assert_eq!(recovered_id, id);
        assert_eq!(recovered, local);
        let mut fake = Fake::default();
        let mut client = fake.client(service, [record(REMOTE, 110), record(REMOTE, 110)]);
        let preview = client
            .pull_epub_at(&recovered, &card, limits(), || false)
            .unwrap();
        confirm(&preview, &recovered, id, &store);
        assert!(!primary.try_exists().unwrap());
        assert_eq!(fs::read(&backup).unwrap(), b"2:1:628");
        assert_eq!(fs::read(&staged).unwrap(), b"2:2:0");
        let undo = preview
            .apply_remote_at(&recovered, id, &card, limits(), || false, &mut store)
            .unwrap()
            .unwrap();
        assert_eq!(fake.methods(), ["GET", "GET"]);
        assert!(!staged.try_exists().unwrap());
        assert_eq!(fs::read(&backup).unwrap(), b"2:1:628");
        assert_eq!(boot(root).session().displayed(), Some(TARGET));
        undo.undo_at(TARGET, &card, limits(), || false, &mut store)
            .unwrap();
        check_restart(root, id);
        assert_eq!(outside_state(root), before);

        let (id, local) = snapshot(&card, &store);
        let sender = DuringConfirmation {
            gets: 0,
            turn: || {
                let mut app = boot(root);
                app.step(
                    &mut Panel,
                    Event::Button(Button::Page(Input::Next)),
                    &SHELF_LABELS,
                )
                .unwrap();
                assert!(
                    app.session()
                        .reader()
                        .page_text()
                        .starts_with("The Other Key")
                );
                assert_eq!(fs::read(&primary).unwrap(), b"2:2:0");
            },
        };
        let mut client =
            Client::loopback(sender, 8787, service, "test", "test", "sim", "sim").unwrap();
        let preview = client
            .pull_epub_at(&local, &card, limits(), || false)
            .unwrap();
        confirm(&preview, &local, id, &store);
        assert!(matches!(
            preview.apply_remote_at(&local, id, &card, limits(), || false, &mut store),
            Err(RestoreError::Review(Error::Changed))
        ));
        assert_eq!(fs::read(&primary).unwrap(), b"2:2:0");
        assert_eq!(fs::read(&backup).unwrap(), b"2:1:628");
        assert!(!staged.try_exists().unwrap());
        let app = boot(root);
        assert_eq!(app.session().reader().book_id(), id);
        assert_eq!(app.session().screen().size(), 25);
        assert_eq!(app.session().displayed(), store.load(id).unwrap());
        assert!(
            app.session()
                .reader()
                .page_text()
                .starts_with("The Other Key")
        );
        drop(app);
        assert_eq!(outside_state(root), before);
    }
}

#[test]
fn staged_match_without_a_committed_save_cannot_authorize_restore() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let mount = Mount::new("uncommitted");
        let root = &mount.0;
        let before = seed_crosspoint(root);
        save_second_book(root);
        let card = Card::new(File::open(root.join("Books/B.epub")).unwrap());
        let mut store = FileProgressStore::on_fat(root.join("Sinopia"));
        let (id, local) = snapshot(&card, &store);
        let mut fake = Fake::default();
        let mut client = fake.client(service, [record(REMOTE, 110), record(REMOTE, 110)]);
        let preview = client
            .pull_epub_at(&local, &card, limits(), || false)
            .unwrap();
        confirm(&preview, &local, id, &store);

        // Model a damaged card after confirmation. Only the staging slot
        // still has the exact bytes that the review expects.
        let primary = root.join(format!("Sinopia/{id}.position"));
        let backup = primary.with_extension("bak");
        let staged = primary.with_extension("new");
        fs::rename(&primary, &staged).unwrap();
        fs::write(&backup, b"2:1:").unwrap();
        assert!(matches!(
            preview.apply_remote_at(&local, id, &card, limits(), || false, &mut store),
            Err(RestoreError::Review(Error::Changed))
        ));
        assert_eq!(fake.methods(), ["GET", "GET"]);
        assert_eq!(store.load(id).unwrap(), None);
        let app = boot(root);
        assert_eq!(app.session().reader().book_id(), id);
        assert!(
            app.session()
                .reader()
                .page_text()
                .starts_with("The Harbour Bell")
        );
        drop(app);
        assert!(!primary.try_exists().unwrap());
        assert_eq!(fs::read(&staged).unwrap(), b"2:1:628");
        assert_eq!(fs::read(&backup).unwrap(), b"2:1:");
        assert_eq!(outside_state(root), before);
    }
}

struct RejectTurn;

impl sinopia_core::Display for RejectTurn {
    type Error = std::io::Error;

    fn present(&mut self, _: &sinopia_core::Frame) -> std::io::Result<()> {
        Err(std::io::Error::other("turn refresh rejected"))
    }
}

#[test]
fn bookorbit_restore_survives_hidden_sleep_and_rejected_turn() {
    use sinopia_core::ReadingPosition;
    use sinopia_device::overview::OverviewScan;

    let mount = Mount::new("bookorbit-sleep");
    let root = &mount.0;
    let before = seed_crosspoint(root);
    save_second_book(root);
    let mut fake = Fake::default();
    let card = Card::new(File::open(root.join("Books/B.epub")).unwrap());
    let state = root.join("Sinopia");
    let mut store = FileProgressStore::on_fat(&state);
    let (id, local) = snapshot(&card, &store);
    let primary = state.join(format!("{id}.position"));
    let saved = |position, turns| {
        assert_eq!(
            fs::read_to_string(&primary).unwrap(),
            sinopia_storage::record::encode(position)
        );
        assert!(!primary.with_extension("new").try_exists().unwrap());
        let progress = FileProgressStore::on_fat(&state);
        assert_eq!(progress.load(id).unwrap(), Some(position));
        let mut history = OverviewScan::open(&state).unwrap();
        while !history.advance(1).unwrap() {}
        assert_eq!(history.skipped(), 0);
        assert_eq!(history.overview().books, 1);
        assert_eq!(history.overview().totals.turns, turns);
    };
    saved(local.position, 2);
    let mut client = fake.client(
        Service::BookOrbit,
        [record(REMOTE, 110), record(REMOTE, 110)],
    );
    let preview = client
        .pull_epub_at(&local, &card, limits(), || false)
        .unwrap();
    confirm(&preview, &local, id, &store);
    saved(local.position, 2);
    let undo = preview
        .apply_remote_at(&local, id, &card, limits(), || false, &mut store)
        .unwrap()
        .unwrap();
    saved(TARGET, 2);
    assert_eq!(fake.methods(), ["GET", "GET"]);

    let reopen = |anchor: ReadingPosition, excerpt: &str, turns| {
        let app = boot(root);
        let session = app.session();
        assert_eq!(session.reader().book_id(), id);
        assert_eq!(session.screen().size(), 25);
        assert!(!session.screen().menu_open());
        assert_eq!(session.displayed(), Some(anchor));
        let reader = session.reader();
        assert_eq!(reader.position().chapter, anchor.chapter);
        let byte = anchor.byte_offset as usize;
        assert!(reader.page_range().contains(&byte));
        assert!(reader.page_text()[byte - reader.page_range().start..].starts_with(excerpt));
        assert_eq!(session.tools().totals().turns, turns);
        app
    };
    let remote = "sea went missing, Nell was in the clock tower";
    let next = Event::Button(Button::Page(Input::Next));
    let mut app = reopen(TARGET, remote, 2);
    // Leave a pending type change hiding the page, then sleep and lose RAM.
    app.step(&mut Panel, Event::Button(Button::Middle), &SHELF_LABELS)
        .unwrap();
    assert!(app.session().screen().menu_open());
    let hidden = app.session().tools().totals();
    for event in [next, Event::Sleep, next] {
        app.step(&mut Panel, event, &SHELF_LABELS).unwrap();
    }
    assert!(app.sleeping());
    assert_eq!(app.session().screen().menu_size(), Some(26));
    assert_eq!(app.session().tools().totals(), hidden);
    assert_eq!(app.session().displayed(), Some(TARGET));
    drop(app);
    saved(TARGET, 2);
    assert_eq!(outside_state(root), before);

    let mut app = reopen(TARGET, remote, 2);
    let failure = app.step(&mut RejectTurn, next, &SHELF_LABELS).unwrap_err();
    assert_eq!(failure.to_string(), "turn refresh rejected");
    // The layout moved to chapter two, but the panel never showed it.
    let buoy = ReadingPosition {
        chapter: Some(1),
        byte_offset: 0,
    };
    assert_eq!(app.session().screen().anchor(), buoy);
    assert_eq!(app.session().displayed(), Some(TARGET));
    assert_eq!(app.session().tools().totals().turns, 2);
    drop(app);
    saved(TARGET, 2);

    let mut app = reopen(TARGET, remote, 2);
    app.step(&mut Panel, next, &SHELF_LABELS).unwrap();
    assert_eq!(app.session().displayed(), Some(buoy));
    assert_eq!(app.session().tools().totals().turns, 3);
    drop(app);
    saved(buoy, 3);
    assert!(matches!(
        undo.undo_at(TARGET, &card, limits(), || false, &mut store),
        Err(RestoreError::Review(Error::Changed))
    ));
    drop(reopen(buoy, "The Green Buoy", 3));
    saved(buoy, 3);
    assert_eq!(fs::read(primary.with_extension("bak")).unwrap(), b"2:0:54");
    assert_eq!(fake.methods(), ["GET", "GET"]);
    assert_eq!(outside_state(root), before);
}
