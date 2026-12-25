use super::*;
use crate::sdcard::Session;

fn staged(card: &Card, bytes: &[u8]) -> Download {
    let mut download = Download::start(&card.0).unwrap();
    for chunk in bytes.chunks(311) {
        download.append(chunk).unwrap();
    }
    download
}

fn mounted(card: &Card) -> App<'_> {
    let mut app = App::open(&card.0, Limits::embedded().frame(480, 800).unwrap()).unwrap();
    app.start(&mut Panel).unwrap();
    app
}

#[test]
fn unmarked_download_refreshes_empty_shelf_and_reopens_on_fresh_mount() {
    let card = scratch();
    let mut frame = Limits::embedded().frame(480, 800).unwrap();
    let mut session =
        Session::mounted(&card.0, &frame, crate::sdcard::three_button_labels).unwrap();
    session
        .present_library(&mut frame, &mut Panel, &SHELF_LABELS)
        .unwrap();
    assert!(session.shelf().unwrap().books().is_empty());
    let download = staged(&card, EPUB);
    assert!(mounted(&card).session().shelf().unwrap().books().is_empty());
    let path = download.finish(|| false).unwrap();
    let id = Publication::open(EPUB).unwrap().book_id();
    assert_eq!(path, card.0.join(format!("Sinopia/Books/{id}.epub")));
    assert_eq!(fs::read(&path).unwrap(), EPUB);
    assert_eq!(fs::read_dir(&card.0).unwrap().count(), 1);
    assert_eq!(fs::read_dir(card.0.join("Sinopia")).unwrap().count(), 1);
    assert!(session.refresh_shelf(&mut frame, &SHELF_LABELS).unwrap());
    assert_eq!(session.shelf().unwrap().selected().unwrap().id, Some(id));
    assert!(session.displayed().is_none());
    let mut app = mounted(&card);
    assert_eq!(
        app.session().shelf().unwrap().selected().unwrap().title,
        "The Tide Clock"
    );
    app.step(&mut Panel, Button(Middle), &SHELF_LABELS).unwrap();
    assert_eq!(app.session().path(), Some(path.as_path()));
    app.step(&mut Panel, Button(Page(Input::Next)), &SHELF_LABELS)
        .unwrap();
    let position = app.session().displayed().unwrap();
    drop(app);
    let resumed = mounted(&card);
    assert_eq!(resumed.session().path(), Some(path.as_path()));
    assert_eq!(resumed.session().displayed(), Some(position));
}

#[test]
fn a_download_during_reading_preserves_the_frame_selection_and_position() {
    let card = scratch();
    fs::create_dir(card.0.join("Books")).unwrap();
    let source = card.0.join("fixture");
    fs::write(&source, EPUB).unwrap();
    let original = card.0.join("Books/original.epub");
    another_epub(&source, &original);
    let mut frame = Limits::embedded().frame(480, 800).unwrap();
    let mut session =
        Session::mounted(&card.0, &frame, crate::sdcard::three_button_labels).unwrap();
    session
        .present_library(&mut frame, &mut Panel, &SHELF_LABELS)
        .unwrap();
    session.press(&mut frame, &mut Panel, Middle).unwrap();
    session
        .press(&mut frame, &mut Panel, Page(Input::Next))
        .unwrap();
    let before = session.displayed().unwrap();
    let saved = card
        .0
        .join(format!("Sinopia/{}.position", session.reader().book_id()));
    let bytes = fs::read(&saved).unwrap();
    let pixels = frame.pixels().to_vec();
    staged(&card, EPUB).finish(|| false).unwrap();
    assert!(!session.refresh_shelf(&mut frame, &SHELF_LABELS).unwrap());
    assert!(frame.pixels() == pixels);
    assert_eq!(session.displayed(), Some(before));
    assert_eq!(session.path(), Some(original.as_path()));
    assert_eq!(fs::read(saved).unwrap(), bytes);
    drop(session);
    let app = mounted(&card);
    assert_eq!(app.session().path(), Some(original.as_path()));
    assert_eq!(app.session().displayed(), Some(before));
}

#[test]
fn only_the_exact_download_folder_joins_existing_shelves() {
    let card = scratch();
    for dir in [
        "Books",
        "Sinopia/Books/nested",
        "Sinopia/library",
        "Sinopia/Other",
    ] {
        fs::create_dir_all(card.0.join(dir)).unwrap();
        fs::write(card.0.join(dir).join("keep.epub"), EPUB).unwrap();
    }
    fs::write(card.0.join("Sinopia/keep.epub"), EPUB).unwrap();
    let path = staged(&card, EPUB).finish(|| false).unwrap();
    let mut app = mounted(&card);
    let first = card.0.join("Books/keep.epub");
    assert_eq!(
        app.session().shelf().unwrap().selected().unwrap().locations,
        core::slice::from_ref(&first)
    );
    app.step(&mut Panel, Button(Page(Input::Next)), &SHELF_LABELS)
        .unwrap();
    assert_eq!(
        app.session().shelf().unwrap().selected().unwrap().locations,
        core::slice::from_ref(&path)
    );
    app.step(&mut Panel, Button(Page(Input::Next)), &SHELF_LABELS)
        .unwrap();
    assert_eq!(
        app.session().shelf().unwrap().selected().unwrap().locations,
        [path]
    );
    assert_eq!(fs::read(first).unwrap(), EPUB);
    assert_eq!(fs::read_dir(card.0.join("Books")).unwrap().count(), 1);
    assert!(import(&card).is_err()); // Host fixture still requires the marker.
}

#[test]
fn abandoned_invalid_cancelled_and_oversized_downloads_are_never_published() {
    let card = scratch();
    let dir = card.0.join("Sinopia/Books");
    drop(staged(&card, &EPUB[..127]));
    let stale = dir.join("SINO0000.TMP");
    fs::write(&stale, b"prior").unwrap();
    for bytes in [&[][..], b"not a book", &EPUB[..127]] {
        assert_eq!(
            staged(&card, bytes).finish(|| false).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }
    for stop in [1, 5, 12] {
        let polls = Cell::new(0);
        let result = staged(&card, EPUB).finish(|| {
            polls.set(polls.get() + 1);
            polls.get() == stop
        });
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Interrupted);
    }
    let mut download = Download::start(&card.0).unwrap();
    let buf = [0; 16384];
    for _ in 0..(32 << 20) / buf.len() {
        download.append(&buf).unwrap();
    }
    assert_eq!(
        download.append(&[0]).unwrap_err().kind(),
        ErrorKind::FileTooLarge
    );
    assert!(download.append(EPUB).is_err());
    assert!(download.finish(|| false).is_err());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert_eq!(fs::read(stale).unwrap(), b"prior");
}

#[test]
fn last_cancel_poll_precedes_publication_and_collisions_preserve_prior_bytes() {
    let card = scratch();
    let polls = Cell::new(0);
    let path = staged(&card, EPUB)
        .finish(|| {
            polls.set(polls.get() + 1);
            false
        })
        .unwrap();
    fs::remove_file(&path).unwrap();
    let result = staged(&card, EPUB).finish(|| {
        polls.set(polls.get() - 1);
        polls.get() == 0
    });
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Interrupted);
    assert!(!path.exists());
    for occupied in [path.clone(), path.with_extension("EPUB")] {
        fs::write(&occupied, b"already here").unwrap();
        let result = staged(&card, EPUB).finish(|| false);
        assert_eq!(result.unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&occupied).unwrap(), b"already here");
        fs::remove_file(occupied).unwrap();
    }
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn links_cannot_redirect_staging_discovery_or_publication() {
    use std::os::unix::fs::symlink;
    let other = scratch();
    let target = other.0.join("protected.epub");
    fs::write(&target, EPUB).unwrap();
    for dir in ["root", "Sinopia", "Sinopia/Books"] {
        let card = scratch();
        let linked = card.0.join(dir);
        fs::create_dir_all(linked.parent().unwrap()).unwrap();
        symlink(&other.0, &linked).unwrap();
        let root = if dir == "root" { &linked } else { &card.0 };
        assert!(Download::start(root).is_err());
        if dir == "Sinopia/Books" {
            assert!(mounted(&card).session().shelf().unwrap().books().is_empty());
        }
    }
    let card = scratch();
    let books = card.0.join("Sinopia/Books");
    fs::create_dir_all(&books).unwrap();
    symlink(&target, books.join("SINO0000.TMP")).unwrap();
    let id = Publication::open(EPUB).unwrap().book_id();
    symlink(&target, books.join(format!("{id}.epub"))).unwrap();
    assert!(staged(&card, EPUB).finish(|| false).is_err());
    assert_eq!(fs::read_dir(&books).unwrap().count(), 2);
    assert_eq!(fs::read_dir(&other.0).unwrap().count(), 1);
    assert_eq!(fs::read(&target).unwrap(), EPUB);
}

fn acquisition(origin: &str, path: &str) -> Option<Acquisition> {
    let mut form = crate::x4::connect::Form::tailnet();
    assert!(form.restore("secret-wifi", origin, "secret-user", true));
    Acquisition::new(&form, path)
}

const ORIGIN: &str = "https://reader.example";
const URL: &str = "/api/v1/opds/8/download?fileId=3&variant=original";

#[test]
fn bounded_catalog_record_distinguishes_source_file_and_variant_without_urls() {
    let card = scratch();
    let key = acquisition(ORIGIN, URL).unwrap();
    let path = staged(&card, EPUB)
        .finish_catalog(Some(key), || false)
        .unwrap();
    let id = Publication::open(EPUB).unwrap().book_id();
    assert_eq!(key.lookup(&card.0), Some(id));
    let same = acquisition(
        "https://READER.example:443/",
        "/api/v1/opds/8/download?variant=original&fileId=3",
    )
    .unwrap();
    assert_eq!(same.lookup(&card.0), Some(id));
    for (origin, path) in [
        ("https://reader", URL),
        ("https://reader.example:8443", URL),
        ("https://second.example", URL),
        (ORIGIN, "/api/v1/opds/8/download?fileId=4&variant=original"),
        (ORIGIN, "/api/v1/opds/8/download?fileId=3&variant=updated"),
        (ORIGIN, "/api/v1/opds/9/download?fileId=3&variant=original"),
    ] {
        assert_eq!(acquisition(origin, path).unwrap().lookup(&card.0), None);
    }
    for missing in [
        "/api/v1/opds/download",
        "/api/v1/opds//download",
        "/api/v1/opds/../download",
        "/api/v1/opds/8/download?fileId=1&fileId=2",
        "/api/v1/opds/8/download?signature=secret",
    ] {
        assert!(acquisition(ORIGIN, missing).is_none());
    }
    let dir = card.0.join("Sinopia/OPDS");
    let slot = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    let record = fs::read_to_string(&slot).unwrap();
    assert!(record.len() <= 64 && record.contains(&format!("{id}")));
    assert!(
        !["secret", "reader", "original", "/", "fileId"]
            .iter()
            .any(|v| record.contains(v))
    );
    fs::remove_file(&path).unwrap();
    assert_eq!(key.lookup(&card.0), None);
    fs::write(path, EPUB).unwrap();
    fs::write(&slot, &record[..record.len() - 1]).unwrap();
    assert_eq!(key.lookup(&card.0), None);
}

#[test]
fn verified_duplicate_recovers_legacy_association_and_changed_edition_keeps_both_files() {
    let card = scratch();
    let key = acquisition(ORIGIN, URL).unwrap();
    let path = staged(&card, EPUB).finish(|| false).unwrap();
    assert!(key.lookup(&card.0).is_none());
    assert_eq!(
        staged(&card, EPUB)
            .finish_catalog(Some(key), || false)
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    let first = key.lookup(&card.0).unwrap();
    let new = card.0.join("edition");
    another_epub(&path, &new);
    let changed = fs::read(&new).unwrap();
    assert!(
        staged(&card, &changed)
            .finish_catalog(Some(key), || true)
            .is_err()
    );
    assert_eq!(key.lookup(&card.0), Some(first));
    let second = staged(&card, &changed)
        .finish_catalog(Some(key), || false)
        .unwrap();
    assert_ne!(key.lookup(&card.0).unwrap(), first);
    assert_eq!(fs::read(path).unwrap(), EPUB);
    assert_eq!(fs::read(second).unwrap(), changed);
}

#[test]
fn duplicate_filename_alone_never_binds_a_different_publication() {
    let card = scratch();
    let key = acquisition(ORIGIN, URL).unwrap();
    let path = staged(&card, EPUB).finish(|| false).unwrap();
    let copy = card.0.join("old");
    fs::rename(&path, &copy).unwrap();
    another_epub(&copy, &path);
    assert!(
        staged(&card, EPUB)
            .finish_catalog(Some(key), || false)
            .is_err()
    );
    assert_eq!(key.lookup(&card.0), None);
    let mut frame = Limits::embedded().frame(480, 800).unwrap();
    let mut session =
        Session::mounted(&card.0, &frame, crate::sdcard::three_button_labels).unwrap();
    assert!(
        !session
            .open_download(
                Publication::open(EPUB).unwrap().book_id(),
                &mut frame,
                &mut Panel,
                None
            )
            .unwrap()
    );
}

#[test]
fn rejected_local_open_retains_the_active_book_and_last_selection() {
    struct Reject;
    impl Display for Reject {
        type Error = io::Error;
        fn present(&mut self, _: &Frame) -> io::Result<()> {
            Err(io::Error::other("declined"))
        }
    }
    let card = scratch();
    let original = staged(&card, EPUB).finish(|| false).unwrap();
    let mut frame = Limits::embedded().frame(480, 800).unwrap();
    let mut session =
        Session::mounted(&card.0, &frame, crate::sdcard::three_button_labels).unwrap();
    session
        .present_library(&mut frame, &mut Panel, &SHELF_LABELS)
        .unwrap();
    session.press(&mut frame, &mut Panel, Middle).unwrap();
    session
        .press(&mut frame, &mut Panel, Page(Input::Next))
        .unwrap();
    let anchor = session.displayed();
    let selection = card.0.join("Sinopia/last.id");
    let saved = fs::read(&selection).unwrap();
    let other = card.0.join("other");
    another_epub(&original, &other);
    let key = acquisition(ORIGIN, URL).unwrap();
    let path = staged(&card, &fs::read(other).unwrap())
        .finish_catalog(Some(key), || false)
        .unwrap();
    let id = key.lookup(&card.0).unwrap();
    session.suspend_reading();
    assert!(
        session
            .open_download(id, &mut frame, &mut Reject, None)
            .is_err()
    );
    assert_eq!(session.displayed(), anchor);
    assert_eq!(session.path(), Some(original.as_path()));
    assert_eq!(fs::read(&selection).unwrap(), saved);
    assert!(
        session
            .open_download(id, &mut frame, &mut Panel, None)
            .unwrap()
    );
    assert_eq!(session.path(), Some(path.as_path()));
    assert_eq!(fs::read_to_string(selection).unwrap(), format!("{id}"));
}

#[cfg(unix)]
#[test]
fn index_and_book_links_do_not_escape_the_card() {
    use std::os::unix::fs::symlink;
    let card = scratch();
    let key = acquisition(ORIGIN, URL).unwrap();
    let path = staged(&card, EPUB)
        .finish_catalog(Some(key), || false)
        .unwrap();
    let dir = card.0.join("Sinopia/OPDS");
    let saved = card.0.join("saved");
    fs::rename(&dir, &saved).unwrap();
    symlink(&saved, &dir).unwrap();
    assert!(key.lookup(&card.0).is_none());
    fs::remove_file(&dir).unwrap();
    fs::rename(&saved, &dir).unwrap();
    fs::rename(&path, &saved).unwrap();
    symlink(&saved, &path).unwrap();
    assert!(key.lookup(&card.0).is_none());
    assert!(
        staged(&card, EPUB)
            .finish_catalog(Some(key), || false)
            .is_err()
    );
    assert_eq!(fs::read(saved).unwrap(), EPUB);
}
