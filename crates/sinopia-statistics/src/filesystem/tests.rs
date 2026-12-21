use super::*;
use crate::{Cause::*, Event, Session, Totals, Update};
use sinopia_core::{Publication, ReadingPosition};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("sinopia-stats-{}-{n}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn open() -> Event {
    let sample = include_bytes!("../../../sinopia-core/tests/fixtures/the-tide-clock.epub");
    Event {
        book: Publication::open(&sample[..]).unwrap().book_id(),
        position: ReadingPosition {
            chapter: Some(0),
            byte_offset: 0,
        },
        elapsed_ms: 0,
        day: None,
        cause: Open,
    }
}

#[test]
fn restart_replay_and_stale_saves_preserve_one_session() {
    let dir = TempDir::new();
    let open = open();
    let book = open.book;
    let store = FileStore::new(&dir.0);
    let (empty, skipped) = store.load(book).unwrap();
    assert_eq!(skipped, 0);
    let id = empty.next_id().unwrap();
    let replay_to_suspend = || {
        let mut session = Session::start(id, open, 100).unwrap();
        let turn = Event {
            position: ReadingPosition {
                chapter: Some(1),
                byte_offset: 0,
            },
            cause: Turn,
            elapsed_ms: 20,
            day: Some(10),
            ..open
        };
        session.apply(turn);
        assert_eq!(
            session.apply(Event {
                cause: Suspend,
                elapsed_ms: 50,
                ..turn
            }),
            Update::Flush
        );
        session
    };
    let checkpoint = replay_to_suspend().record().clone();
    assert!(store.save(&checkpoint).unwrap());
    assert!(!store.save(&checkpoint).unwrap());

    let restarted = FileStore::new(&dir.0);
    let (history, skipped) = restarted.load(book).unwrap();
    assert_eq!(skipped, 0);
    assert_eq!(history.records().next(), Some(&checkpoint));
    assert_eq!(history.next_id(), Some(id + 1));
    assert_eq!(history.totals(None).active_ms, 50);

    // Recover by replaying the original trace with the same id and origin.
    let mut replay = replay_to_suspend();
    assert!(!restarted.save(replay.record()).unwrap());
    let resume = Event {
        cause: Resume,
        elapsed_ms: 9_000,
        position: checkpoint.position(),
        day: Some(11),
        ..open
    };
    replay.apply(resume);
    assert_eq!(
        replay.apply(Event {
            cause: Close,
            elapsed_ms: 9_040,
            ..resume
        }),
        Update::Flush
    );
    assert!(restarted.save(replay.record()).unwrap());
    assert!(!restarted.save(&checkpoint).unwrap());
    assert!(!restarted.save(replay.record()).unwrap());

    let (history, skipped) = store.load(book).unwrap();
    assert_eq!(skipped, 0);
    assert_eq!(history.records().next(), Some(replay.record()));
    assert_eq!(
        history
            .last_seven_days(Some(11))
            .unwrap()
            .map(|d| d.active_ms),
        [40, 30, 0, 0, 0, 0, 0]
    );
    assert_eq!(
        history.totals(Some(11)),
        Totals {
            sessions: 1,
            turns: 1,
            active_ms: 90,
            undated_ms: 20,
            today_ms: Some(40)
        }
    );

    // A real reopen has a fresh monotonic origin. No sleep or downtime accrues.
    let mut next = Session::start(history.next_id().unwrap(), open, 100).unwrap();
    next.apply(Event {
        cause: Close,
        elapsed_ms: 10,
        ..open
    });
    store.save(next.record()).unwrap();
    let (history, _) = store.load(book).unwrap();
    assert_eq!(
        history
            .last_seven_days(Some(11))
            .unwrap()
            .map(|d| d.active_ms),
        [40, 30, 0, 0, 0, 0, 0]
    );
    assert_eq!(
        history.totals(Some(10)),
        Totals {
            sessions: 2,
            turns: 1,
            active_ms: 100,
            undated_ms: 30,
            today_ms: Some(30)
        }
    );
}

#[test]
fn interrupted_and_damaged_writes_do_not_hide_other_sessions_or_reuse_ids() {
    let dir = TempDir::new();
    let store = FileStore::new(&dir.0);
    let open = open();
    let root = dir.0.join(open.book.to_string());
    for id in 1..=4 {
        let mut session = Session::start(id, open, 100).unwrap();
        session.apply(Event {
            cause: Close,
            elapsed_ms: 30,
            ..open
        });
        store.save(session.record()).unwrap();
    }
    fs::write(root.join("1.123.0.tmp"), "partial").unwrap();
    fs::write(root.join("2.session"), "1 torn").unwrap();
    let mut damaged = fs::read(root.join("3.session")).unwrap();
    damaged[0] ^= 1;
    fs::write(root.join("3.session"), damaged).unwrap();
    fs::write(root.join("4.session"), [0xff; 4097]).unwrap();
    fs::copy(root.join("1.session"), root.join("5.session")).unwrap();
    let (history, skipped) = store.load(open.book).unwrap();
    assert_eq!(skipped, 4);
    assert_eq!(history.totals(None).sessions, 1);
    assert_eq!(history.totals(None).active_ms, 30);
    assert_eq!(history.next_id(), Some(6));
    let retry = Session::start(2, open, 100).unwrap();
    assert_eq!(
        store.save(retry.record()).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        fs::read_to_string(root.join("2.session")).unwrap(),
        "1 torn"
    );
}

#[test]
fn failed_frame_keeps_the_displayed_anchor_and_a_retry_counts_once() {
    let dir = TempDir::new();
    let store = FileStore::new(&dir.0);
    let open = open();
    let mut session = Session::start(1, open, 30_000).unwrap();
    // Layout advanced to the next chapter, but the panel rejected its frame.
    let attempt = Event {
        cause: FailedTurn,
        position: ReadingPosition {
            chapter: Some(1),
            byte_offset: 0,
        },
        elapsed_ms: 27_000,
        ..open
    };
    session.apply(attempt);
    assert!(store.save(session.record()).unwrap());
    let (history, skipped) = store.load(open.book).unwrap();
    assert_eq!(skipped, 0);
    let failed = history.records().next().unwrap();
    assert_eq!(failed.position(), open.position);
    assert_eq!(failed.turns(), 0);
    assert_eq!(failed.active_ms(), 27_000);

    let retry = Event {
        cause: Turn,
        elapsed_ms: 45_000,
        ..attempt
    };
    session.apply(retry);
    session.apply(retry);
    session.apply(Event {
        cause: Close,
        elapsed_ms: 54_000,
        ..retry
    });
    assert!(store.save(session.record()).unwrap());
    assert!(!store.save(failed).unwrap());
    let (recovered, skipped) = FileStore::new(&dir.0).load(open.book).unwrap();
    assert_eq!(skipped, 0);
    assert_eq!(
        recovered.records().next().unwrap().position(),
        retry.position
    );
    // The failure did not renew the original 30s budget. The retry earned 9s.
    assert_eq!(
        recovered.totals(None),
        Totals {
            sessions: 1,
            turns: 1,
            active_ms: 39_000,
            undated_ms: 39_000,
            today_ms: None,
        }
    );
}

#[test]
fn failed_save_does_not_consume_the_checkpoint() {
    let dir = TempDir::new();
    let blocked = dir.0.join("unavailable");
    fs::write(&blocked, "occupied").unwrap();
    let store = FileStore::new(&blocked);
    let open = open();
    let mut session = Session::start(1, open, 100).unwrap();
    session.apply(Event {
        cause: Suspend,
        elapsed_ms: 20,
        ..open
    });
    assert!(store.save(session.record()).is_err());
    session.apply(Event {
        cause: Resume,
        elapsed_ms: 40,
        ..open
    });
    session.apply(Event {
        cause: Close,
        elapsed_ms: 60,
        ..open
    });
    fs::remove_file(&blocked).unwrap();
    assert!(store.save(session.record()).unwrap());
    assert_eq!(store.load(open.book).unwrap().0.totals(None).active_ms, 40);
}
