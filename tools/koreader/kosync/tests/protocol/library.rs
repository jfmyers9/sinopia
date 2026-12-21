//! A shelf location can change between a review and a local write.
use super::{BOOK, FONT, Fake, REMOTE, TARGET, check_passage, record, sample, simulated_capture};
use sinopia_core::{
    BookId, ProgressStore, Publication, ReadingPosition, TextReader, TextStyle,
    controls::{Change, Command, ReaderScreen},
};
use sinopia_device::shelf::Actions;
use sinopia_kosync::{Document, Error, Local, RestoreError, Service, Undo, whole_book_fraction};
use sinopia_reader::Limits;
use sinopia_storage::{
    FileProgressStore,
    library::{
        EpubShelf,
        marks::{self, Marks},
    },
};
use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    rc::Rc,
};

const FAVOURITE: Marks = Marks {
    favourite: true,
    finished: false,
};
const FINISHED: Marks = Marks {
    favourite: false,
    finished: true,
};
const BOTH: Marks = Marks {
    favourite: true,
    finished: true,
};

pub(super) enum Mark {
    Favourite,
    Finished,
}

pub(super) fn toggle_mark(state: &Path, shelf: &mut EpubShelf<5>, mark: Mark) {
    let mut actions = Actions::new(state);
    actions.refresh(shelf);
    assert_eq!(actions.open(shelf), Change::Opened);
    if let Mark::Finished = mark {
        assert_eq!(actions.command(Command::Down, shelf), Change::Redraw);
    }
    assert_eq!(actions.command(Command::Select, shelf), Change::Closed);
}

struct Library {
    root: PathBuf,
    books: PathBuf,
    state: PathBuf,
}

impl Drop for Library {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Library {
    fn new(case: &str) -> Self {
        let root = std::env::temp_dir().join(format!("sinopia-sync-{case}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let library = Self {
            books: root.join("Books"),
            state: root.join("state"),
            root,
        };
        fs::create_dir(&library.books).unwrap();
        let path = library.books.join("clock.epub");
        fs::write(&path, BOOK).unwrap();
        let original = library.select(&path);
        let (local, _) = sample();
        library.store().save(original.id, local.position).unwrap();
        library.toggle(&path, Mark::Favourite);
        library.check(&path, FAVOURITE, local.position);
        library
    }

    fn store(&self) -> FileProgressStore {
        FileProgressStore::new(&self.state)
    }

    fn shelf(&self, path: &Path) -> EpubShelf<5> {
        let shelf = EpubShelf::open(&self.books, Some(path)).unwrap();
        // A missing requested path would otherwise silently select the first row.
        assert!(
            shelf
                .selected()
                .unwrap()
                .locations
                .iter()
                .any(|p| p == path)
        );
        shelf
    }

    fn select(&self, path: &Path) -> Book {
        let id = self.shelf(path).selected().unwrap().id.unwrap();
        let bytes = fs::read(path).unwrap();
        assert_eq!(Publication::open(bytes.as_slice()).unwrap().book_id(), id);
        Book { id, bytes }
    }

    fn toggle(&self, path: &Path, mark: Mark) {
        toggle_mark(&self.state, &mut self.shelf(path), mark);
    }

    fn check(&self, path: &Path, flags: Marks, position: ReadingPosition) {
        let book = self.select(path);
        assert_eq!(marks::load(&self.state, book.id).unwrap(), flags);
        assert_eq!(self.store().load(book.id).unwrap(), Some(position));
    }
}

struct Book {
    id: BookId,
    bytes: Vec<u8>,
}

impl Book {
    fn publication(&self) -> Publication<'_> {
        Publication::open(self.bytes.as_slice()).unwrap()
    }

    fn snapshot(&self, store: &mut FileProgressStore, modified: u64) -> Local {
        let book = self.publication();
        let position = book.saved_position(store).unwrap().unwrap();
        Local {
            position,
            document: Document::fingerprint(Cursor::new(&self.bytes)).unwrap(),
            whole_book_fraction: whole_book_fraction(&book, position).unwrap(),
            modified,
        }
    }

    fn accept(&self, service: Service, store: &mut FileProgressStore, modified: u64) -> Undo {
        let (_, map) = simulated_capture();
        let local = self.snapshot(store, modified);
        let mut fake = Fake::default();
        let mut client = fake.client(service, [record(REMOTE, 110), record(REMOTE, 110)]);
        let preview = client.pull(&local, &map).unwrap();
        assert_eq!(preview.incoming().unwrap().position, TARGET);
        let current = self.snapshot(store, modified);
        let undo = preview
            .apply_remote(&current, self.id, &self.bytes, store)
            .unwrap()
            .unwrap();
        assert_eq!(fake.methods(), ["GET", "GET"]);
        assert!(
            fake.sent
                .iter()
                .all(|r| r.url.ends_with(local.document.digest()))
        );
        undo
    }

    fn resume(&self, store: &mut FileProgressStore) -> ReaderScreen<'_> {
        let frame = Limits::embedded().frame(800, 480).unwrap();
        let book = self.publication();
        let saved = book.saved_position(store).unwrap().unwrap();
        let reader =
            TextReader::from_publication(Rc::new(book), 0, FONT, &frame, TextStyle::new(24))
                .unwrap();
        let mut screen = ReaderScreen::new(reader, FONT, 24);
        assert!(screen.restore(saved).unwrap());
        assert_eq!(screen.anchor(), saved);
        if saved == TARGET {
            check_passage(&screen, TARGET, "sea went missing");
        }
        screen
    }

    fn turn(&self, store: &mut FileProgressStore) -> ReadingPosition {
        let mut screen = self.resume(store);
        let before = screen.anchor();
        let frame = Limits::embedded().frame(800, 480).unwrap();
        assert_eq!(
            screen.handle(Command::Right, &frame).unwrap(),
            Change::Turned
        );
        assert_ne!(screen.anchor(), before);
        store.save(self.id, screen.anchor()).unwrap();
        screen.anchor()
    }
}

#[test]
fn rename_then_duplicate_share_reviewed_progress_and_reject_stale_writes() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let library = Library::new("copies");
        let (local, map) = simulated_capture();
        let mut store = library.store();
        let renamed = library.books.join("The Tide Clock.epub");
        fs::rename(library.books.join("clock.epub"), &renamed).unwrap();
        library.check(&renamed, FAVOURITE, local.position);
        let first = library.select(&renamed);
        assert_eq!(first.snapshot(&mut store, 100), local);
        let undo = first.accept(service, &mut store, 100);
        library.check(&renamed, FAVOURITE, TARGET);

        let copy = library.books.join("Backup.epub");
        fs::copy(&renamed, &copy).unwrap();
        let shelf = library.shelf(&copy);
        assert_eq!(shelf.books().len(), 1);
        assert_eq!(shelf.selected().unwrap().locations.len(), 2);
        let second = library.select(&copy);
        assert_eq!(first.id, second.id);
        library.toggle(&copy, Mark::Finished);
        library.check(&renamed, BOTH, TARGET);
        let live = second.resume(&mut store).anchor();
        assert_eq!(live, TARGET);
        undo.undo(live, &second.bytes, &mut store).unwrap();
        library.check(&renamed, BOTH, local.position);
        check_passage(
            &first.resume(&mut store),
            local.position,
            "need the other key",
        );

        // A queued decision on the copy cannot erase a turn via the renamed file.
        let cached = second.snapshot(&mut store, 100);
        let mut fake = Fake::default();
        let mut client = fake.client(service, [record(REMOTE, 110), record(REMOTE, 110)]);
        let pending = client.pull(&cached, &map).unwrap();
        let turned = first.turn(&mut store);
        assert!(matches!(
            pending.apply_remote(&cached, second.id, &second.bytes, &mut store),
            Err(RestoreError::Review(Error::Changed))
        ));
        assert_eq!(fake.methods(), ["GET", "GET"]);
        library.check(&copy, BOTH, turned);

        let undo = second.accept(service, &mut store, 101);
        assert_eq!(library.select(&renamed).resume(&mut store).anchor(), TARGET);
        let turned = first.turn(&mut store);
        assert!(matches!(
            undo.undo(TARGET, &second.bytes, &mut store),
            Err(RestoreError::Review(Error::Changed))
        ));
        library.check(&copy, BOTH, turned);
        library.check(&renamed, BOTH, turned);
        assert_eq!(library.select(&copy).resume(&mut store).anchor(), turned);
    }
}

enum Archive {
    Repacked,
    Revised,
}

// Keep title, author and both passages. Let zipfile update sizes and checksums.
fn rewrite(source: &Path, destination: &Path, archive: Archive) {
    let status = std::process::Command::new("python3")
        .args([
            "-c",
            r#"
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as src, zipfile.ZipFile(sys.argv[2], "w") as dst:
    for entry in src.infolist():
        data = src.read(entry)
        if sys.argv[3] == "repack":
            entry.compress_type = zipfile.ZIP_STORED
        elif entry.filename == "OPS/text/part 1.xhtml":
            assert data.count(b"a piece of toast") == 1
            data = data.replace(b"a piece of toast", b"a slice of toast")
        dst.writestr(entry, data)
"#,
        ])
        .arg(source)
        .arg(destination)
        .arg(match archive {
            Archive::Repacked => "repack",
            Archive::Revised => "revise",
        })
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn replacement_at_the_same_path_cannot_inherit_review_marks_or_progress() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let library = Library::new("edition");
        let mut store = library.store();
        let path = library.books.join("clock.epub");
        let copy = library.books.join("Original.epub");
        fs::copy(&path, &copy).unwrap();
        let original = library.select(&path);
        let prior = original.snapshot(&mut store, 100);
        let (_, map) = simulated_capture();
        let mut fake = Fake::default();
        let mut client = fake.client(service, [record(REMOTE, 110), record(REMOTE, 110)]);
        let pending = client.pull(&prior, &map).unwrap();
        rewrite(&copy, &path, Archive::Revised);
        let shelf = library.shelf(&path);
        let rows = shelf.books();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, rows[1].title);
        assert_eq!(rows[0].author, rows[1].author);
        let revised = library.select(&path);
        assert_ne!(original.id, revised.id);
        assert_eq!(
            marks::load(&library.state, revised.id).unwrap(),
            Marks::default()
        );
        assert_eq!(
            revised.publication().saved_position(&mut store).unwrap(),
            None
        );

        // Even a matching prior anchor cannot authorize a different edition.
        library.toggle(&path, Mark::Finished);
        store.save(revised.id, prior.position).unwrap();
        let current = revised.snapshot(&mut store, 100);
        assert_ne!(prior.document, current.document);
        let mut screen = revised.resume(&mut store);
        check_passage(&screen, prior.position, "need the other key");
        assert!(screen.restore(TARGET).unwrap());
        check_passage(&screen, TARGET, "sea went missing");
        drop(screen);
        assert!(matches!(
            pending.apply_remote(&prior, revised.id, &revised.bytes, &mut store),
            Err(RestoreError::Review(Error::WrongDocument))
        ));
        assert!(matches!(
            client.pull(&current, &map),
            Err(Error::WrongDocument)
        ));
        assert_eq!(fake.methods(), ["GET", "GET"]);
        library.check(&copy, FAVOURITE, prior.position);
        library.check(&path, FINISHED, prior.position);

        let undo = library.select(&copy).accept(service, &mut store, 100);
        library.check(&path, FINISHED, prior.position);
        library.check(&copy, FAVOURITE, TARGET);
        assert!(matches!(
            undo.undo(TARGET, &revised.bytes, &mut store),
            Err(RestoreError::Review(Error::WrongDocument))
        ));
        library.toggle(&path, Mark::Finished);
        library.check(&path, Marks::default(), prior.position);
        library.check(&copy, FAVOURITE, TARGET);
    }
}

#[test]
fn repacked_copy_shares_local_state_but_cannot_reuse_the_binary_mapping() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let library = Library::new("repacked");
        let path = library.books.join("clock.epub");
        let copy = library.books.join("Stored.epub");
        rewrite(&path, &copy, Archive::Repacked);
        let mut store = library.store();
        let original = library.select(&path);
        let repacked = library.select(&copy);
        assert_eq!(original.id, repacked.id);
        let (local, map) = simulated_capture();
        let current = repacked.snapshot(&mut store, 100);
        assert_ne!(local.document, current.document);
        assert_eq!(current.position, local.position);
        let mut fake = Fake::default();
        let mut client = fake.client(service, []);
        assert!(matches!(
            client.pull(&current, &map),
            Err(Error::WrongDocument)
        ));
        assert!(fake.sent.is_empty());

        let undo = original.accept(service, &mut store, 100);
        let live = repacked.resume(&mut store).anchor();
        assert_eq!(live, TARGET);
        assert!(matches!(
            undo.undo(live, &repacked.bytes, &mut store),
            Err(RestoreError::Review(Error::WrongDocument))
        ));
        library.check(&path, FAVOURITE, TARGET);
        library.check(&copy, FAVOURITE, TARGET);
    }
}
