//! Scripted wire responses exercise the real auth, seekable mapping,
//! confirmation GET, PUT and readback. No network or user settings.
use super::*;
use sinopia_core::Publication;
use sinopia_kosync::{Request, Response};
use std::{fs, path::PathBuf};

const EPUB: &[u8] = include_bytes!("../../../../tests/fixtures/the-tide-clock.epub");
const DOC: &str = "cb7cb42d05988b4a87504f2163a6af36";
const FIRST: ReadingPosition = ReadingPosition {
    chapter: Some(0),
    byte_offset: 54,
};
const NEXT: ReadingPosition = ReadingPosition {
    chapter: Some(1),
    byte_offset: 439,
};
const POINTER: &str = "/body/DocFragment[2]/body/p[1]/em/text().0";
const OTHER: &str = "/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25";

fn remote(pointer: &str, time: u64) -> String {
    format!(r#"{{"document":"{DOC}","percentage":0.02,"progress":"{pointer}","timestamp":{time}}}"#)
}

struct Peer {
    record: String,
    change_on_get: Option<(usize, String)>,
    offline: bool,
    denied: bool,
    gets: usize,
    puts: usize,
    verify: bool,
    lose_ack: bool,
    service: Service,
}
impl Sender for &mut Peer {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        if self.offline {
            return Err(TransportError::Offline);
        }
        assert_eq!(
            request.url.contains("/api/v1/koreader/"),
            self.service == Service::BookOrbit
        );
        let body = if request.url.ends_with("/users/auth") {
            r#"{"authorized":"OK"}"#.to_owned()
        } else if request.method == "PUT" {
            self.puts += 1;
            let update = String::from_utf8(request.body).unwrap();
            assert_eq!(
                update.contains("\"timestamp\""),
                self.service == Service::BookOrbit
            );
            if self.verify {
                self.record = update;
            }
            if self.lose_ack {
                return Err(TransportError::Timeout);
            }
            format!(r#"{{"document":"{DOC}","timestamp":77}}"#)
        } else {
            assert!(request.url.ends_with(DOC));
            self.gets += 1;
            if let Some((n, new)) = &self.change_on_get
                && self.gets == *n
            {
                self.record = new.clone();
            }
            self.record.clone()
        };
        Ok(Response {
            status: if self.denied { 401 } else { 200 },
            headers: vec![],
            body: body.into_bytes(),
        })
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    dirs: ProgressDirs,
    path: PathBuf,
    id: BookId,
    account: Account,
    peer: Peer,
    cancel: Cancellation,
}
impl Fixture {
    fn new(service: Service) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("clock.epub");
        fs::write(&path, EPUB).unwrap();
        let dirs = ProgressDirs {
            current: root.path().join("progress"),
            previous: None,
        };
        let id = Publication::open(EPUB).unwrap().book_id();
        let account = Account {
            origin: "https://books.example.org".into(),
            user: "reader@example.org".into(),
            password: "test-password".into(),
            service,
            device: "desktop-fixture".into(),
        };
        let peer = Peer {
            record: remote(POINTER, 10),
            change_on_get: None,
            offline: false,
            denied: false,
            gets: 0,
            puts: 0,
            verify: true,
            lose_ack: false,
            service,
        };
        Self {
            _root: root,
            dirs,
            path,
            id,
            account,
            peer,
            cancel: Cancellation::default(),
        }
    }
    fn prepare(&mut self) -> Result<Session, Failure> {
        prepare_with(
            &self.account,
            &self.path,
            &self.dirs,
            self.id,
            opening_save(&self.dirs, self.id)?,
            &self.cancel,
            &mut self.peer,
        )
    }
    fn finish(&mut self, mut session: Session) -> Result<(), Failure> {
        session.finish_with(&self.account, &self.cancel, &mut self.peer)
    }
    fn save(&self, p: ReadingPosition) {
        self.dirs.open_store().save(self.id, p).unwrap();
    }
    fn load(&self) -> Option<ReadingPosition> {
        self.dirs.open_store().load(self.id).unwrap()
    }
    fn file(&self) -> PathBuf {
        self.dirs.current.join(format!("{}.position", self.id))
    }
}

#[test]
fn exact_restore_only_at_activation_then_guarded_close_and_restart() {
    fn sendable<T: Send>() {}
    sendable::<Session>();
    for mode in [Service::KoSync, Service::BookOrbit] {
        let mut f = Fixture::new(mode);
        let last = |f: &Fixture, user: &str| {
            confirmed(
                &f.dirs.current,
                &f.path,
                f.id,
                &f.account.origin,
                mode,
                user,
            )
            .unwrap()
        };
        assert_eq!(last(&f, &f.account.user), None);
        assert!(!f.dirs.current.exists());
        let mut session = f.prepare().unwrap();
        assert!(session.restore_target().is_some());
        assert_eq!(session.opening_position(), None);
        assert_eq!(f.load(), None);
        assert_eq!(f.peer.gets, 2);
        assert_eq!(session.activate(), Ok(Some(FIRST)));
        assert_eq!(session.activate(), Err(Conflict));
        assert_eq!(f.load(), Some(FIRST));
        f.save(NEXT);
        assert_eq!(last(&f, &f.account.user), Some(FIRST));
        assert_eq!(last(&f, "another-reader"), None);
        session.expect_close(NEXT);
        f.finish(session).unwrap();
        assert_eq!((f.peer.gets, f.peer.puts), (5, 1));
        assert_eq!(last(&f, &f.account.user), Some(NEXT));
        f.peer.record = remote(POINTER, 100);
        let mut next = f.prepare().unwrap();
        assert_eq!(next.opening_position(), Some(NEXT));
        assert_eq!(next.activate(), Ok(Some(FIRST)));
        next.expect_close(FIRST);
        f.finish(next).unwrap();
        assert_eq!(f.peer.puts, 1);
        for item in fs::read_dir(&f.dirs.current).unwrap() {
            let path = item.unwrap().path();
            let text = fs::read_to_string(path).unwrap();
            for secret in [
                &f.account.origin,
                &f.account.user,
                &f.account.password,
                &f.account.device,
            ] {
                assert!(!text.contains(secret));
            }
        }
    }
}

#[test]
fn offline_retry_preserves_event_time_and_requires_unchanged_remote_revision() {
    for changed in [false, true] {
        let mut f = Fixture::new(Service::BookOrbit);
        let mut first = f.prepare().unwrap();
        first.activate().unwrap();
        f.save(NEXT);
        File::options()
            .write(true)
            .open(f.file())
            .unwrap()
            .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(946684800))
            .unwrap();
        f.peer.offline = true;
        assert_eq!(f.finish(first), Err(Failure::Offline));
        assert_eq!(f.prepare().err(), Some(Failure::Offline));
        assert_eq!(f.load(), Some(NEXT));
        f.peer.offline = false;
        if changed {
            f.peer.record = remote(POINTER, 11);
            assert_eq!(f.prepare().err(), Some(Conflict));
            assert_eq!(f.peer.puts, 0);
        } else {
            let mut session = f.prepare().unwrap();
            assert!(session.pending());
            assert_eq!(session.activate(), Ok(None));
            f.finish(session).unwrap();
            assert_eq!(f.peer.puts, 1);
            assert!(f.peer.record.contains("\"timestamp\":946684800"));
        }
    }
}

#[test]
fn stale_remote_confirmations_block_both_directions_and_missed_ack_is_rechecked() {
    let mut f = Fixture::new(Service::KoSync);
    f.peer.change_on_get = Some((2, remote(POINTER, 11)));
    assert_eq!(f.prepare().err(), Some(Conflict));
    assert_eq!(f.load(), None);
    let mut session = f.prepare().unwrap();
    let mut replacement = f.account.clone();
    replacement.user = "different-reader".into();
    assert_eq!(session.check_account(&replacement), Err(Conflict));
    assert_eq!(session.check_account(&f.account), Ok(()));
    session.activate().unwrap();
    f.save(NEXT);
    f.peer.change_on_get = Some((6, remote(POINTER, 12)));
    assert_eq!(f.finish(session), Err(Conflict));
    assert_eq!(f.peer.puts, 0);
    assert_eq!(f.load(), Some(NEXT));
    f.peer.record = remote(OTHER, 13);
    let mut session = f.prepare().unwrap();
    assert_eq!(session.activate(), Ok(None));
    f.save(FIRST);
    f.peer.verify = false;
    assert_eq!(f.finish(session), Err(Conflict));
}

#[test]
fn interrupted_or_stale_books_and_changed_endpoint_do_not_upload() {
    for change in 0..5 {
        let mut f = Fixture::new(Service::KoSync);
        let mut session = f.prepare().unwrap();
        session.activate().unwrap();
        f.save(NEXT);
        session.expect_close(NEXT);
        match change {
            0 => f.cancel.cancel(),
            1 => fs::write(&f.path, b"other edition").unwrap(),
            2 => f.account.origin = "https://other.example.org".into(),
            3 => f.account.user = "other".into(),
            _ => f.save(FIRST),
        }
        assert_eq!(f.finish(session), Err(Conflict));
        assert_eq!(f.peer.puts, 0);
    }
}

#[test]
fn cancelled_or_late_results_never_replace_a_local_turn() {
    let mut f = Fixture::new(Service::KoSync);
    let mut late = f.prepare().unwrap();
    f.save(NEXT);
    assert_eq!(late.activate(), Err(Conflict));
    assert_eq!(f.load(), Some(NEXT));
    drop(late);
    assert_eq!(f.prepare().err(), Some(Conflict));
    let mut f = Fixture::new(Service::KoSync);
    let mut late = f.prepare().unwrap();
    f.cancel.cancel();
    assert_eq!(late.activate(), Err(Conflict));
    assert_eq!(f.load(), None);
}

#[test]
fn missing_damaged_unmapped_and_unauthorized_records_do_not_enable_blind_writes() {
    let mut f = Fixture::new(Service::KoSync);
    f.peer.denied = true;
    assert_eq!(f.prepare().err(), Some(Failure::Credentials));
    f.peer.denied = false;
    f.peer.record = remote("/unmapped", 20);
    assert_eq!(f.prepare().err(), Some(Conflict));
    assert_eq!(f.load(), None);
    f.peer.record = "{}".into();
    let mut session = f.prepare().unwrap();
    assert_eq!(session.activate(), Ok(None));
    f.finish(session).unwrap();
    assert_eq!(f.peer.puts, 0);
    assert_eq!(f.load(), None);
    for raw in ["broken", "2:4294967295:1", "1:1:1", "2:1:999999"] {
        fs::write(f.file(), raw).unwrap();
        assert!(f.prepare().is_err());
        assert_eq!(fs::read_to_string(f.file()).unwrap(), raw);
    }
}

#[test]
fn manual_agreement_allows_an_exact_move_on_the_other_reader_but_not_another_account() {
    let mut f = Fixture::new(Service::KoSync);
    f.save(FIRST);
    let captured = f.prepare().unwrap();
    let record = copy_revision(captured.remote.as_ref().unwrap());
    drop(captured);
    f.peer.record = remote(OTHER, 25);
    assert_eq!(f.prepare().err(), Some(Conflict));
    let snap = DesktopSnapshot::open(&f.path, f.dirs.clone(), f.cancel.clone()).unwrap();
    remember_review(
        &snap,
        &f.account.origin,
        f.account.service,
        &f.account.user,
        Some(&record),
        FIRST,
    );
    let original = f.account.user.clone();
    f.account.user = "other".into();
    assert_eq!(f.prepare().err(), Some(Conflict));
    f.account.user = original;
    let mut session = f.prepare().unwrap();
    assert_eq!(session.activate(), Ok(Some(NEXT)));
    assert_eq!(f.load(), Some(NEXT));
    session.expect_close(NEXT);
    // The real transport is configured with an unreachable loopback endpoint
    // only for a cancellation check, before any network I/O is possible.
    f.account.origin = "http://127.0.0.1:1".into();
    f.cancel.cancel();
    assert_eq!(session.finish(&f.account, &f.cancel), Err(Conflict));
    assert_eq!(
        prepare(&f.account, &f.path, &f.dirs, f.id, Some(NEXT), &f.cancel).err(),
        Some(Unavailable)
    );
}

#[test]
fn simultaneous_sessions_and_replaced_markers_do_not_write() {
    let mut f = Fixture::new(Service::KoSync);
    let mut first = f.prepare().unwrap();
    first.activate().unwrap();
    assert_eq!(f.prepare().err(), Some(Conflict));
    f.save(NEXT);
    let marker = fs::read_dir(&f.dirs.current)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "kosync"))
        .unwrap();
    fs::write(marker, b"unrecognized").unwrap();
    assert_eq!(f.finish(first), Err(Conflict));
    assert_eq!(f.peer.puts, 0);
    assert_eq!(f.load(), Some(NEXT));
}

#[test]
fn lost_ack_requires_exact_readback_from_the_same_device_and_no_second_put() {
    for change in 0..4 {
        let mut f = Fixture::new(Service::BookOrbit);
        f.save(FIRST);
        let mut session = f.prepare().unwrap();
        f.save(NEXT);
        session.moved(FIRST, NEXT).unwrap();
        session.expect_close(NEXT);
        f.peer.lose_ack = true;
        assert_eq!(
            session.finish_with(&f.account, &f.cancel, &mut f.peer),
            Err(Failure::Offline)
        );
        assert_eq!(f.peer.puts, 1);
        match change {
            0 => (),
            1 => f.peer.record = f.peer.record.replace("desktop-fixture", "other-device"),
            2 => f.peer.record = remote(POINTER, 88),
            _ => f.save(FIRST),
        }
        assert_eq!(
            f.finish(session),
            if change == 0 { Ok(()) } else { Err(Conflict) }
        );
        assert_eq!(f.peer.puts, 1);
    }
}

#[test]
fn moved_activation_refuses_a_late_restore_an_unpersisted_turn_and_a_changed_remote() {
    let mut f = Fixture::new(Service::KoSync);
    let mut session = f.prepare().unwrap();
    f.save(NEXT);
    assert_eq!(session.moved(FIRST, NEXT), Err(Conflict));
    assert_eq!(f.load(), Some(NEXT));
    drop(session);
    f.save(FIRST);
    let mut session = f.prepare().unwrap();
    assert_eq!(session.moved(FIRST, NEXT), Err(Conflict));
    f.save(NEXT);
    session.moved(FIRST, NEXT).unwrap();
    session.expect_close(NEXT);
    f.peer.record = remote(POINTER, 99);
    assert_eq!(f.finish(session), Err(Conflict));
    assert_eq!(f.peer.puts, 0);
}

#[test]
fn interrupted_first_edit_on_empty_server_requires_fresh_checks_and_readback() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let mut f = Fixture::new(service);
        f.peer.record = "{}".into();
        f.save(NEXT);
        let edit = Edit {
            book: f.id,
            at: NEXT,
            edition: Edition::read(&f.path).unwrap(),
        };
        let ledger = Ledger::for_account(&f.dirs.current, &f.account).unwrap();
        ledger.remember(edit).unwrap();
        let mut session = f.prepare().unwrap();
        assert!(!session.pending());
        session.resume_edit(ledger.read().unwrap()[0]).unwrap();
        assert!(session.pending());
        assert_eq!(session.activate(), Ok(None));
        session.expect_close(NEXT);
        f.peer.lose_ack = true;
        assert_eq!(
            session.finish_with(&f.account, &f.cancel, &mut f.peer),
            Err(Failure::Offline)
        );
        assert_eq!(f.peer.puts, 1);
        drop(session);
        // Reopening with the exact remote passage must acknowledge it
        // without sending a second PUT.
        let mut reopened = f.prepare().unwrap();
        reopened.resume_edit(edit).unwrap();
        assert!(!reopened.pending());
        assert_eq!(reopened.activate(), Ok(None));
        f.finish(reopened).unwrap();
        assert_eq!(f.peer.puts, 1);
    }
}

#[test]
fn interrupted_edit_does_not_override_changed_remote_edition_or_save() {
    let mut f = Fixture::new(Service::KoSync);
    f.peer.record = "{}".into();
    f.save(NEXT);
    let edit = Edit {
        book: f.id,
        at: NEXT,
        edition: Edition::read(&f.path).unwrap(),
    };
    let mut session = f.prepare().unwrap();
    assert_eq!(
        session.resume_edit(Edit { at: FIRST, ..edit }),
        Err(Conflict)
    );
    let different = f.path.with_extension("copy");
    fs::copy(&f.path, &different).unwrap();
    #[cfg(unix)]
    assert_eq!(
        session.resume_edit(Edit {
            edition: Edition::read(&different).unwrap(),
            ..edit
        }),
        Err(Conflict)
    );
    session.resume_edit(edit).unwrap();
    session.activate().unwrap();
    session.expect_close(NEXT);
    f.peer.record = remote(POINTER, 55);
    assert_eq!(f.finish(session), Err(Conflict));
    assert_eq!(f.peer.puts, 0);
    assert_eq!(f.load(), Some(NEXT));
}

#[test]
fn pending_records_are_account_scoped_and_clear_only_the_confirmed_turn() {
    let f = Fixture::new(Service::BookOrbit);
    let edit = Edit {
        book: f.id,
        at: FIRST,
        edition: Edition::read(&f.path).unwrap(),
    };
    let ledger = Ledger::for_account(&f.dirs.current, &f.account).unwrap();
    ledger.remember(edit).unwrap();
    for field in 0..3 {
        let mut account = f.account.clone();
        match field {
            0 => account.user = "other".into(),
            1 => account.service = Service::KoSync,
            _ => account.origin = "https://other.example.org".into(),
        }
        assert!(
            Ledger::for_account(&f.dirs.current, &account)
                .unwrap()
                .read()
                .unwrap()
                .is_empty()
        );
    }
    let later = Edit { at: NEXT, ..edit };
    ledger.remember(later).unwrap();
    ledger.confirm(edit).unwrap();
    assert!(ledger.read().unwrap() == [later]);
    let pending = fs::read_dir(&f.dirs.current)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|ext| ext == "pending-sync-v1"))
        .unwrap();
    let bytes = fs::read_to_string(&pending).unwrap();
    for private in [
        &f.account.user,
        &f.account.password,
        &f.account.origin,
        &f.path.display().to_string(),
    ] {
        assert!(!bytes.contains(private));
    }
    fs::write(
        &pending,
        bytes.replace(&record::encode(NEXT), &record::encode(FIRST)),
    )
    .unwrap();
    assert_eq!(ledger.read().err(), Some(Conflict));
    assert_eq!(ledger.remember(later), Err(Conflict));
}

#[test]
fn forgetting_an_offline_turn_keeps_the_save_and_agreement_but_blocks_unattended_retry() {
    let mut f = Fixture::new(Service::BookOrbit);
    let mut first = f.prepare().unwrap();
    first.activate().unwrap();
    f.save(NEXT);
    f.peer.offline = true;
    assert_eq!(f.finish(first), Err(Failure::Offline));
    f.peer.offline = false;
    let edit = Edit {
        book: f.id,
        at: NEXT,
        edition: Edition::read(&f.path).unwrap(),
    };
    let ledger = Ledger::for_account(&f.dirs.current, &f.account).unwrap();
    ledger.remember(edit).unwrap();
    let ready = f.prepare().unwrap();
    assert!(ready.pending());
    assert!(ledger.forget(edit).is_err(), "live sync owns this book");
    drop(ready);
    ledger.forget(edit).unwrap();
    assert!(ledger.read().unwrap().is_empty());
    assert_eq!(f.load(), Some(NEXT));
    assert_eq!(
        confirmed(
            &f.dirs.current,
            &f.path,
            f.id,
            &f.account.origin,
            f.account.service,
            &f.account.user
        )
        .unwrap(),
        Some(FIRST)
    );
    let before = f.peer.gets;
    assert_eq!(f.prepare().err(), Some(Conflict));
    assert_eq!(f.peer.gets, before);
    assert_eq!(f.peer.puts, 0);
    assert!(!ledger.dismissed(f.id, Some(FIRST)).unwrap());
    assert!(ledger.dismissed(f.id, Some(NEXT)).unwrap());
}
