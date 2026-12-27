//! Host-only X4 Pro boots on disposable files. App owns the first FAT save.
use super::{BOOK, Card, Fake, REMOTE, limits, record};
use sinopia_core::{
    BookId, Display, Frame, Input, ProgressStore, Publication, ReadingPosition, location, xpointer,
};
use sinopia_esp32::{
    waveshare::Button,
    x4::{App, Event, SHELF_LABELS},
};
use sinopia_kosync::{Document, Error, Evidence, Local, Preview, RestoreError, Sender, Service};
use sinopia_reader::{
    Limits,
    sync::manual::{Choice, Request, Review, Upload},
};
use sinopia_storage::FileProgressStore;
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::Command,
};

const SAVED: ReadingPosition = ReadingPosition {
    chapter: Some(1),
    byte_offset: 774,
};
const EXCERPT: &str = "seventy feet above the street.";
const TARGET: ReadingPosition = ReadingPosition {
    chapter: Some(0),
    byte_offset: 54,
};

#[path = "x4/recovery.rs"]
mod recovery;

#[path = "x4/transfer.rs"]
mod transfer;

struct Mount(PathBuf);

impl Mount {
    fn new(case: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("sinopia-sync-x4-{case}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mount = Self(root);
        prepare_books(&mount.0);
        mount
    }
}

impl Drop for Mount {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Panel;

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(frame.pixels().len(), 48_000);
        Ok(())
    }
}

fn boot(root: &Path) -> App<'_> {
    let mut app = App::open(root, Limits::embedded().frame(480, 800).unwrap()).unwrap();
    assert_eq!(app.session().displayed(), None);
    app.start(&mut Panel).unwrap();
    app
}

fn prepare_books(root: &Path) {
    let path = root.join("Books/B.epub");
    fs::create_dir(root.join("Books")).unwrap();
    fs::write(&path, BOOK).unwrap();
    // A different book sorts before the unchanged, fingerprinted sample.
    assert!(
        Command::new("python3")
            .args([
                "-c",
                r#"
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as src, zipfile.ZipFile(sys.argv[2], "x") as dst:
    for entry in src.infolist():
        dst.writestr(entry, src.read(entry).replace(b"The Tide Clock", b"Another Tide Clock"))
"#
            ])
            .arg(path)
            .arg(root.join("Books/A.epub"))
            .status()
            .unwrap()
            .success()
    );
}

fn save_second_book(root: &Path) {
    let mut app = boot(root);
    let next = Button::Page(Input::Next);
    let select = Button::Middle;
    let step = |app: &mut App<'_>, button| {
        app.step(&mut Panel, Event::Button(button), &SHELF_LABELS)
            .unwrap();
    };
    assert_eq!(app.session().shelf().unwrap().books().len(), 2);
    // At 25 px the second turn lands inside the second chapter.
    for button in [next, select, select, next, select, next, next] {
        step(&mut app, button);
    }
    assert_eq!(app.session().displayed(), Some(SAVED));
    for button in [select, next, select] {
        step(&mut app, button);
    }
    assert_eq!(app.session().screen().size(), 26);
    assert_eq!(app.session().displayed(), Some(SAVED));
    step(&mut app, Button::HoldMiddle);
    assert!(app.session().library_open());
}

fn check_restart(root: &Path, id: BookId) {
    let app = boot(root);
    let session = app.session();
    assert_eq!(session.reader().book_id(), id);
    assert_eq!(session.screen().size(), 26);
    assert_eq!(session.displayed(), Some(SAVED));
    // The larger type moved the page boundary. Review must use the saved
    // passage inside the new page, even after a fresh boot.
    let start = session.reader().position();
    assert_eq!(start.chapter, SAVED.chapter);
    assert!(start.byte_offset < SAVED.byte_offset);
    let offset = (SAVED.byte_offset - start.byte_offset) as usize;
    assert!(session.reader().page_text()[offset..].starts_with(EXCERPT));
}

fn snapshot(card: &Card, store: &FileProgressStore) -> (BookId, Local) {
    let book = Publication::with_limits(xpointer::bounded(card, &|| false), limits()).unwrap();
    let id = book.book_id();
    let position = store.load(id).unwrap().unwrap();
    assert_eq!(position, SAVED);
    let local = Local {
        document: Document::fingerprint_at(card, || false).unwrap(),
        position,
        whole_book_fraction: location::fraction(&book, position).unwrap(),
        modified: 0, // The FAT position record carries no event time.
    };
    assert_eq!(local.whole_book_fraction, 1388.0 / 1880.0);
    (id, local)
}

fn confirm(
    preview: &Preview<'_, impl Sender>,
    local: &Local,
    id: BookId,
    store: &FileProgressStore,
) {
    let outgoing = preview.outgoing().unwrap();
    assert_eq!(outgoing.position, SAVED);
    assert_eq!(outgoing.evidence, Evidence::EpubDerived);
    assert_eq!(
        outgoing.pointer,
        "/body[1]/DocFragment[3]/body[1]/p[6]/text()[1].311"
    );
    assert!(outgoing.text.starts_with(EXCERPT));
    let incoming = preview.incoming().unwrap();
    assert_eq!(incoming.evidence, Evidence::EpubDerived);
    assert_eq!(incoming.position, TARGET);
    let menu = Review::new(
        preview.relation(),
        Some(incoming.evidence),
        Some(outgoing.evidence),
        local.modified,
        preview.remote().and_then(|r| r.timestamp),
        Upload::NoDevice,
    );
    assert_eq!(menu.choices(), &[Choice::KeepLocal, Choice::UseRemote]);
    assert_eq!(
        menu.confirm(
            Choice::UseRemote,
            || false,
            || store.load(id).unwrap() == Some(local.position)
        ),
        Ok(Some(Request::Restore))
    );
}

fn review(service: Service) {
    let mount = Mount::new("replacement");
    let root = &mount.0;
    save_second_book(root);

    let path = root.join("Books/B.epub");
    let source = || Card::new(File::open(&path).unwrap());
    let card = source();
    let state = root.join("Sinopia");
    let mut store = FileProgressStore::on_fat(&state);
    let (id, local) = snapshot(&card, &store);
    check_restart(root, id);
    let saved = state.join(format!("{id}.position"));
    let original = fs::read(&saved).unwrap();

    let mut fake = Fake::default();
    let mut client = fake.client(service, (0..4).map(|_| record(REMOTE, 110)));
    let preview = client
        .pull_epub_at(&local, &card, limits(), || false)
        .unwrap();
    confirm(&preview, &local, id, &store);
    assert_eq!(fs::read(&saved).unwrap(), original);
    let undo = preview
        .apply_remote_at(&local, id, &card, limits(), || false, &mut store)
        .unwrap()
        .unwrap();
    let app = boot(root);
    assert_eq!(app.session().displayed(), Some(TARGET));
    assert!(
        app.session()
            .reader()
            .page_text()
            .contains("sea went missing")
    );
    drop(app);
    undo.undo_at(TARGET, &card, limits(), || false, &mut store)
        .unwrap();
    check_restart(root, id);
    assert_eq!(fs::read(&saved).unwrap(), original);

    // Swap the file between preview and apply. A ZIP timestamp change
    // preserves Sinopia's BookId but changes the sampled KOSync fingerprint.
    let preview = client
        .pull_epub_at(&local, &card, limits(), || false)
        .unwrap();
    drop(card);
    let mut changed = BOOK.to_vec();
    changed[10] ^= 1;
    let swap = path.with_extension("swap");
    fs::write(&swap, changed).unwrap();
    fs::rename(swap, &path).unwrap();
    let replacement = source();
    let book =
        Publication::with_limits(xpointer::bounded(&replacement, &|| false), limits()).unwrap();
    assert_eq!(book.book_id(), id);
    drop(book);
    assert_ne!(
        Document::fingerprint_at(&replacement, || false).unwrap(),
        local.document
    );
    assert!(matches!(
        preview.apply_remote_at(&local, id, &replacement, limits(), || false, &mut store),
        Err(RestoreError::Review(Error::WrongDocument))
    ));
    assert!(matches!(
        client.pull_epub_at(&local, &replacement, limits(), || false),
        Err(Error::WrongDocument)
    ));
    assert_eq!(fs::read(&saved).unwrap(), original);
    assert_eq!(store.load(id).unwrap(), Some(SAVED));
    assert_eq!(fake.methods(), ["GET", "GET", "GET", "GET"]);
}

#[test]
fn reflowed_fat_save_survives_seekable_review_undo_and_replacement() {
    for service in [Service::KoSync, Service::BookOrbit] {
        review(service);
    }
}

#[path = "x4/enrollment.rs"]
mod enrollment;
