//! Single-writer SD recovery with a scripted server and disposable card.
use super::{Device, Fake, Host, ORIGINAL, REMOTE, TARGET, book_id, record, simulated_capture};
use sinopia_core::{Frame, ProgressStore, ReadingPosition};
use sinopia_esp32::{sdcard::Session, waveshare};
use sinopia_kosync::{Error, Evidence, Passage, RestoreError, Service, TransportError};
use sinopia_reader::Limits;
use sinopia_storage::FileProgressStore;
use std::fs;

const OLD_TEXT: &str = "need the other key.”";
const NEW_TEXT: &str = "sea went missing, Nell was in the clock tower";

struct Page {
    frame: Frame,
    anchor: ReadingPosition,
    suffix: String,
}

// Read the actual reopened session. Never use the review map, progress
// decoder or a second layout as the source of the expected passage.
fn reopen(card: &Device) -> Page {
    let mut frame = Limits::embedded().frame(480, 800).unwrap();
    let mut session = Session::open(Some(&card.root), &frame, |_| {}).unwrap();
    assert_eq!(session.path().unwrap(), card.root.join("Books/clock.epub"));
    waveshare::render_screen(session.screen(), &mut frame).unwrap();
    session.presented();
    let anchor = session.screen().anchor();
    let reader = session.reader();
    assert_eq!(reader.chapter_index(), anchor.chapter.map(|c| c as usize));
    let range = reader.page_range();
    let byte = anchor.byte_offset as usize;
    assert!(range.contains(&byte));
    let suffix = reader.page_text()[byte - range.start..].to_owned();
    Page {
        frame,
        anchor,
        suffix,
    }
}

impl Page {
    fn check(&self, expected: ReadingPosition, excerpt: &str) {
        assert_eq!(self.anchor, expected);
        assert!(
            self.suffix.starts_with(excerpt),
            "reopened at {:?}",
            self.suffix
        );
    }
}

#[test]
fn interrupted_restore_leaves_an_unpublished_record_until_fresh_review() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let card = Device::new(Host::Waveshare, "interrupted");
        let epub = fs::read(card.root.join("Books/clock.epub")).unwrap();
        let primary = card.record();
        let backup = primary.with_extension("bak");
        let staged = primary.with_extension("new");
        let (local, map) = simulated_capture();
        let mut store = FileProgressStore::on_fat(&card.state);
        store.save(book_id(), ORIGINAL).unwrap();

        // Obstruct rotation after the real FAT writer has synced .new.
        fs::create_dir(&backup).unwrap();
        let mut fake = Fake::default();
        let mut client = fake.client(service, [record(REMOTE, 110), record(REMOTE, 110)]);
        let review = client.pull(&local, &map).unwrap();
        assert!(matches!(
            review.apply_remote(&local, book_id(), &epub, &mut store),
            Err(RestoreError::Store(_))
        ));
        assert_eq!(fake.methods(), ["GET", "GET"]);
        fs::remove_dir(&backup).unwrap();
        let check_unpublished = || {
            assert_eq!(fs::read(&primary).unwrap(), b"2:1:439");
            assert_eq!(fs::read(&staged).unwrap(), b"2:0:54");
            assert!(!backup.exists());
            reopen(&card).check(ORIGINAL, OLD_TEXT);
        };
        check_unpublished();

        // A retry can lose the confirmation GET or have an ambiguous map.
        // Neither permits publishing the bytes left by the first attempt.
        let mut fake = Fake::default();
        let mut client = fake.client(
            service,
            [
                record(REMOTE, 110),
                Err(TransportError::Offline),
                record(REMOTE, 110),
                record(REMOTE, 110),
                record(REMOTE, 110),
            ],
        );
        let review = client.pull(&local, &map).unwrap();
        assert!(matches!(
            review.apply_remote(&local, book_id(), &epub, &mut store),
            Err(RestoreError::Review(Error::Transport(
                TransportError::Offline
            )))
        ));
        check_unpublished();
        let (_, mut ambiguous) = simulated_capture();
        ambiguous.entries.push(Passage {
            position: TARGET,
            pointer: "/body/DocFragment[2]/body/p[1]/em[1]/text().0".into(),
            text: NEW_TEXT.into(),
            evidence: Evidence::ClientVerified,
        });
        let review = client.pull(&local, &ambiguous).unwrap();
        assert!(matches!(
            review.apply_remote(&local, book_id(), &epub, &mut store),
            Err(RestoreError::Review(Error::ReviewOnly))
        ));
        check_unpublished();

        let review = client.pull(&local, &map).unwrap();
        let _undo = review
            .apply_remote(&local, book_id(), &epub, &mut store)
            .unwrap()
            .unwrap();
        assert_eq!(fake.methods(), ["GET"; 5]);
        assert_eq!(fs::read(&primary).unwrap(), b"2:0:54");
        assert_eq!(fs::read(&backup).unwrap(), b"2:1:439");
        assert!(!staged.exists());
        reopen(&card).check(TARGET, NEW_TEXT);
    }
}

#[test]
fn stale_review_cannot_use_staged_undo_as_the_saved_position() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let card = Device::new(Host::Waveshare, "stale-recovery");
        let epub = fs::read(card.root.join("Books/clock.epub")).unwrap();
        let primary = card.record();
        let backup = primary.with_extension("bak");
        let staged = primary.with_extension("new");
        let (local, map) = simulated_capture();
        let mut store = FileProgressStore::on_fat(&card.state);
        store.save(book_id(), ORIGINAL).unwrap();

        let mut queued = Fake::default();
        let mut pending = queued.client(service, [record(REMOTE, 110), record(REMOTE, 110)]);
        let stale = pending.pull(&local, &map).unwrap();
        let mut fake = Fake::default();
        let mut client = fake.client(service, [record(REMOTE, 110), record(REMOTE, 110)]);
        let review = client.pull(&local, &map).unwrap();
        let undo = review
            .apply_remote(&local, book_id(), &epub, &mut store)
            .unwrap()
            .unwrap();
        assert_eq!(fake.methods(), ["GET", "GET"]);

        // Fail undo after staging the old position, then model a reset
        // one rename later. Only .new agrees with the queued snapshot.
        let restored = reopen(&card).anchor;
        assert_eq!(restored, TARGET);
        fs::remove_file(&backup).unwrap();
        fs::create_dir(&backup).unwrap();
        assert!(matches!(
            undo.undo(restored, &epub, &mut store),
            Err(RestoreError::Store(_))
        ));
        assert_eq!(fs::read(&staged).unwrap(), b"2:1:439");
        fs::remove_dir(&backup).unwrap();
        fs::rename(&primary, &backup).unwrap();
        let recovered = reopen(&card);
        recovered.check(TARGET, NEW_TEXT);
        let mut restarted = FileProgressStore::on_fat(&card.state);
        assert_eq!(restarted.load(book_id()).unwrap(), Some(TARGET));
        assert!(matches!(
            stale.apply_remote(&local, book_id(), &epub, &mut restarted),
            Err(RestoreError::Review(Error::Changed))
        ));
        assert_eq!(queued.methods(), ["GET", "GET"]);
        assert!(!primary.exists());
        assert_eq!(fs::read(&backup).unwrap(), b"2:0:54");
        assert_eq!(fs::read(&staged).unwrap(), b"2:1:439");
        reopen(&card).check(TARGET, NEW_TEXT);

        // Negative control. A valid but shifted primary wins over .bak.
        // Identical pixels alone would miss the loss of the first letter.
        fs::write(&primary, b"2:0:55").unwrap();
        let shifted = reopen(&card);
        assert!(shifted.frame.pixels() == recovered.frame.pixels());
        assert_ne!(shifted.anchor, TARGET);
        assert!(shifted.suffix.starts_with("ea went missing, Nell"));
        assert!(!shifted.suffix.starts_with(NEW_TEXT));
    }
}
