#[allow(dead_code)]
mod card {
    use crate as sinopia_esp32;
    use std::format;
    include!("../../../tests/support/card.rs");
}

use super::*;
use crate::{
    sdcard::Shelf,
    waveshare::Button::{HoldMiddle, Middle, Page},
    x4::{App, Event::Button, SHELF_LABELS},
};
use card::{Card, EPUB, another_epub, rewrite_epub};
use core::cell::Cell;
use sinopia_core::{Display, Frame, Input, Publication};
use sinopia_reader::Limits;

// This test binary also includes card.rs in checkpoint_tests. Give
// these fixtures their own namespace rather than two independent counters
// generating the same paths within one process.
fn scratch() -> Card {
    use core::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "sinopia-import-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&path).unwrap();
    Card(path)
}

fn card() -> Card {
    let card = scratch();
    fs::create_dir(card.0.join("Books")).unwrap();
    fs::write(card.0.join("SINOPIA.TST"), MARKER).unwrap();
    card
}

fn import(card: &Card) -> io::Result<PathBuf> {
    stage(&card.0, EPUB, Some(EPUB.len() as u64), EPUB.len(), || false)
}

struct Panel;
impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(frame.pixels().len(), 48_000);
        Ok(())
    }
}

#[test]
fn rescan_finds_exact_bytes_without_changing_active_reader_or_saves() {
    let card = card();
    let source = card.0.join("source");
    fs::write(&source, EPUB).unwrap();
    let original = card.0.join("Books/old.epub");
    another_epub(&source, &original);
    let mut app = App::open(&card.0, Limits::embedded().frame(480, 800).unwrap()).unwrap();
    app.start(&mut Panel).unwrap();
    for key in [Middle, Page(Input::Next), HoldMiddle] {
        app.step(&mut Panel, Button(key), &SHELF_LABELS).unwrap();
    }
    let before = app.session().displayed().unwrap();
    let old = app.session().reader().book_id();
    let position = card.0.join(format!("Sinopia/{old}.position"));
    let saved = fs::read(&position).unwrap();
    let path = import(&card).unwrap();
    assert_eq!(fs::read(&path).unwrap(), EPUB);
    assert_eq!(app.session().shelf().unwrap().books().len(), 1);
    for _ in 0..2 {
        app.step(&mut Panel, Button(HoldMiddle), &SHELF_LABELS)
            .unwrap();
    }
    let shelf = app.session().shelf().unwrap();
    assert_eq!(shelf.books().len(), 2);
    assert_eq!(shelf.selected().unwrap().id, Some(old));
    let new = shelf
        .books()
        .iter()
        .find(|b| b.locations.contains(&path))
        .unwrap();
    assert_eq!(new.title, "The Tide Clock");
    assert_eq!(path, card.0.join(format!("Books/{}.epub", new.id.unwrap())));
    assert_eq!(app.session().displayed(), Some(before));
    assert_eq!(fs::read(position).unwrap(), saved);
    assert_eq!(import(&card).unwrap_err().kind(), ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&path).unwrap(), EPUB);
}

#[test]
fn unmarked_cards_and_case_collisions_are_untouched() {
    let card = card();
    let books = card.0.join("Books");
    let marker = card.0.join("SINOPIA.TST");
    fs::remove_file(&marker).unwrap();
    assert!(import(&card).is_err());
    fs::write(&marker, b"sinopia-x4-test\nextra").unwrap();
    assert!(import(&card).is_err());
    assert_eq!(fs::read_dir(&books).unwrap().count(), 0);
    fs::write(marker, MARKER).unwrap();
    let id = Publication::open(EPUB).unwrap().book_id();
    let other = books.join(format!("{id}.EPUB"));
    fs::write(&other, b"other edition").unwrap();
    assert_eq!(import(&card).unwrap_err().kind(), ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&other).unwrap(), b"other edition");
    assert_eq!(fs::read_dir(&books).unwrap().count(), 1);
    assert!(!card.0.join("Sinopia").exists());
}

#[test]
fn bounded_reads_probe_one_extra_byte_and_discard_length_mismatches() {
    let card = card();
    let books = card.0.join("Books");
    let error = stage(
        &card.0,
        io::empty(),
        Some(MAX_BYTES as u64 + 1),
        usize::MAX,
        || false,
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::FileTooLarge);
    let mut infinite = io::repeat(1).take(100_000);
    let cap = 2 * CHUNK + 9;
    let error = stage(&card.0, &mut infinite, None, cap, || false).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::FileTooLarge);
    assert_eq!(infinite.limit(), (100_000 - cap - 1) as u64);
    for length in [EPUB.len() - 1, EPUB.len() + 1] {
        let error = stage(&card.0, EPUB, Some(length as u64), MAX_BYTES, || false).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
    }
    assert_eq!(fs::read_dir(books).unwrap().count(), 0);
}

#[test]
fn interrupted_stream_and_cancelled_validation_leave_only_prior_files() {
    struct Broken<'a>(&'a Path, usize);
    impl Read for Broken<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            assert!(buf.len() <= CHUNK);
            assert!(Shelf::open(self.0, None)?.books().is_empty());
            if self.1 == 0 {
                return Err(ErrorKind::ConnectionReset.into());
            }
            self.1 -= 1;
            buf[..16].copy_from_slice(&EPUB[..16]);
            Ok(16)
        }
    }
    let card = card();
    let books = card.0.join("Books");
    let stale = books.join("SINO0000.TMP");
    fs::write(&stale, b"interrupted").unwrap();
    let err = stage(&card.0, Broken(&books, 5), None, MAX_BYTES, || false).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::ConnectionReset);
    // Before I/O, during the body, at EOF, and partway through ZIP reads.
    for cancel_at in [1, 3, 5, 12] {
        let polls = Cell::new(0);
        let err = stage(&card.0, EPUB, None, MAX_BYTES, || {
            polls.set(polls.get() + 1);
            polls.get() == cancel_at
        })
        .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Interrupted);
        assert_eq!(fs::read_dir(&books).unwrap().count(), 1);
    }
    assert_eq!(fs::read(stale).unwrap(), b"interrupted");
    import(&card).unwrap();
    assert_eq!(Shelf::open(&books, None).unwrap().books().len(), 1);
}

#[test]
fn damaged_later_spine_item_fails_even_with_valid_first_page() {
    let card = card();
    let source = card.0.join("source");
    let broken = card.0.join("broken");
    fs::write(&source, EPUB).unwrap();
    rewrite_epub(
        &source,
        &broken,
        "Her father opened",
        "</bad>Her father opened",
    );
    let bytes = fs::read(&broken).unwrap();
    assert!(
        Publication::open(bytes.as_slice())
            .unwrap()
            .open_chapter(0)
            .unwrap()
            .is_some()
    );
    for body in [b"error".as_slice(), &EPUB[..100], &bytes] {
        let err = stage(&card.0, body, None, MAX_BYTES, || false).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        #[cfg(feature = "catalog")]
        {
            let mut download = Download::start(&card.0).unwrap();
            download.append(body).unwrap();
            let err = download.finish(|| false).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert_eq!(
                fs::read_dir(card.0.join("Sinopia/Books")).unwrap().count(),
                0
            );
        }
    }
    assert_eq!(fs::read_dir(card.0.join("Books")).unwrap().count(), 0);
}

#[test]
fn fat_rename_checks_the_final_path_and_keeps_completed_bytes() {
    let card = card();
    let books = card.0.join("Books");
    let mut pending = Pending::create(&books).unwrap();
    pending.file_mut().write_all(EPUB).unwrap();
    pending.file_mut().sync_all().unwrap();
    let occupied = books.join("taken.epub");
    fs::write(&occupied, b"preserve").unwrap();
    assert_eq!(
        pending.rename_on_fat(&occupied).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    let dest = books.join("book.epub");
    pending.rename_on_fat(&dest).unwrap();
    drop(pending);
    assert_eq!(fs::read(occupied).unwrap(), b"preserve");
    assert_eq!(fs::read(dest).unwrap(), EPUB);
    assert_eq!(fs::read_dir(books).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn redirected_root_books_marker_and_replaced_staging_are_rejected() {
    use std::os::unix::fs::symlink;
    let scratch = scratch();
    let card = card();
    let alias = scratch.0.join("alias");
    symlink(&card.0, &alias).unwrap();
    assert!(stage(&alias, EPUB, None, MAX_BYTES, || false).is_err());
    let marker = card.0.join("SINOPIA.TST");
    let other = scratch.0.join("other");
    fs::rename(&marker, &other).unwrap();
    symlink(&other, &marker).unwrap();
    assert!(import(&card).is_err());
    fs::remove_file(&marker).unwrap();
    fs::rename(&other, &marker).unwrap();
    let books = card.0.join("Books");
    let mut pending = Pending::create(&books).unwrap();
    fs::remove_file(&pending.path).unwrap();
    fs::write(&pending.path, b"replacement").unwrap();
    assert!(pending.publish(&books.join("book.epub")).is_err());
    drop(pending);
    assert_eq!(
        fs::read(books.join("SINO0000.TMP")).unwrap(),
        b"replacement"
    );
    fs::rename(&books, &other).unwrap();
    symlink(&other, &books).unwrap();
    assert!(import(&card).is_err());
    assert_eq!(fs::read_dir(other).unwrap().count(), 1);
}

#[cfg(feature = "catalog")]
mod catalog;
