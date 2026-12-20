mod common;

use common::{IDLE_MS, trace};
use sinopia_core::{BookId, Frame, TextReader, TextStyle};
use sinopia_statistics::{Cause::*, Event, History, Session, Totals, Update};

fn second_book() -> BookId {
    let font = include_bytes!("../../sinopia-core/tests/fixtures/LiberationSerif-Regular.ttf");
    let frame = Frame::new(480, 800, 384000).unwrap();
    TextReader::new("A second book", font, &frame, TextStyle::new(24))
        .unwrap()
        .book_id()
}

#[test]
fn replay_counts_two_deliberate_turns_and_one_session() {
    let mut events = trace();
    let open = events.next().unwrap();
    let mut history = History::new(open.book);
    let id = history.next_id().unwrap();
    for replay in [false, true] {
        let mut session = Session::start(id, open, IDLE_MS).unwrap();
        let mut checkpoints = Vec::new();
        for event in trace().skip(1) {
            let update = session.apply(event);
            if matches!(event.cause, Suspend | Close) {
                assert_eq!(update, Update::Flush);
                checkpoints.push(session.record().clone());
                assert_eq!(history.insert(session.record()), !replay);
            } else {
                assert_eq!(update, Update::Updated);
            }
        }
        assert_eq!(checkpoints.len(), 2);
        assert_eq!(checkpoints[0].active_ms(), 49_000);
        assert!(!checkpoints[0].closed());
        assert!(checkpoints[1].closed());
        assert!(!history.insert(&checkpoints[0]));
        assert_eq!(
            session.apply(Event {
                cause: Close,
                elapsed_ms: u64::MAX,
                ..open
            }),
            Update::Ignored
        );
        // 10 + 5 before the menu, one 30s budget, 4 before sleep, 6 after.
        assert_eq!(
            history.totals(None),
            Totals {
                sessions: 1,
                turns: 2,
                active_ms: 55_000,
                undated_ms: 55_000,
                today_ms: None
            }
        );
    }
}

#[test]
fn visibility_and_sleep_are_independent_and_repeated_notifications_do_not_extend_idle() {
    let open = trace().next().unwrap();
    let mut session = Session::start(1, open, 10).unwrap();
    for (elapsed_ms, cause) in [
        (2, Hidden),
        (10, Suspend),
        (30, Resume),
        (40, Shown),
        (43, Shown),
        (44, Resume),
        (45, Reflow),
        (46, FailedTurn),
        (47, Jump),
        (48, Turn), // unchanged position
        (100, Suspend),
        (130, Hidden),
        (140, Shown),
        (180, Resume),
        (183, Close),
    ] {
        session.apply(Event {
            cause,
            elapsed_ms,
            ..open
        });
    }
    assert_eq!(session.record().active_ms(), 2 + 10 + 3);
    assert_eq!(session.record().turns(), 0);
}

#[test]
fn dates_label_intervals_without_changing_monotonic_time_or_idle_budget() {
    let open = trace().next().unwrap();
    let mut session = Session::start(1, open, 100).unwrap();
    for (elapsed_ms, day) in [(20, Some(10)), (40, Some(11)), (70, Some(9)), (500, None)] {
        session.apply(Event {
            cause: Clock,
            elapsed_ms,
            day,
            ..open
        });
    }
    let mut history = History::new(open.book);
    history.insert(session.record());
    assert_eq!(
        history.totals(Some(11)),
        Totals {
            sessions: 1,
            turns: 0,
            active_ms: 100,
            undated_ms: 20,
            today_ms: Some(30)
        }
    );
    assert_eq!(history.totals(Some(9)).today_ms, Some(30));
    assert_eq!(history.totals(Some(12)).today_ms, Some(0));
    assert_eq!(history.totals(None).today_ms, None);
}

#[test]
fn new_monotonic_origins_and_session_numbers_are_local_to_each_open_and_book() {
    let open = trace().next().unwrap();
    let other = Event {
        book: second_book(),
        ..open
    };
    let mut a = History::new(open.book);
    let mut b = History::new(other.book);
    for (history, start, ms) in [(&mut a, open, 50), (&mut b, other, 20)] {
        let mut session = Session::start(history.next_id().unwrap(), start, IDLE_MS).unwrap();
        let mut turn = Event {
            cause: Turn,
            elapsed_ms: ms,
            ..start
        };
        turn.position.byte_offset += 1;
        session.apply(turn);
        session.apply(turn);
        session.apply(Event {
            cause: Close,
            ..turn
        });
        assert!(history.insert(session.record()));
    }
    let mut next = Session::start(a.next_id().unwrap(), open, IDLE_MS).unwrap();
    next.apply(Event {
        cause: Close,
        elapsed_ms: 5,
        ..open
    });
    assert!(!b.insert(next.record()));
    assert!(a.insert(next.record()));
    assert_eq!(
        a.totals(None),
        Totals {
            sessions: 2,
            turns: 1,
            active_ms: 55,
            undated_ms: 55,
            today_ms: None
        }
    );
    assert_eq!(
        b.totals(None),
        Totals {
            sessions: 1,
            turns: 1,
            active_ms: 20,
            undated_ms: 20,
            today_ms: None
        }
    );
}

#[test]
fn invalid_events_cannot_rewind_the_clock_or_change_books() {
    let open = Event {
        elapsed_ms: 100,
        ..trace().next().unwrap()
    };
    assert!(
        Session::start(
            1,
            Event {
                cause: Jump,
                ..open
            },
            IDLE_MS
        )
        .is_none()
    );
    let mut session = Session::start(1, open, IDLE_MS).unwrap();
    for event in [
        Event {
            cause: Hidden,
            elapsed_ms: 99,
            ..open
        },
        Event {
            cause: Close,
            book: second_book(),
            elapsed_ms: 900,
            ..open
        },
        Event {
            elapsed_ms: 500,
            ..open
        },
    ] {
        assert_eq!(session.apply(event), Update::Ignored);
    }
    session.apply(Event {
        cause: Close,
        elapsed_ms: 110,
        ..open
    });
    assert_eq!(session.record().active_ms(), 10);
}

#[test]
fn portable_checkpoint_is_bound_to_its_book_and_session() {
    use sinopia_statistics::Record;
    let mut open = trace().next().unwrap();
    let other = open.book;
    open.book = second_book();
    open.position.chapter = None;
    open.day = Some(-1);
    let mut session = Session::start(7, open, u64::MAX).unwrap();
    session.apply(Event {
        cause: Close,
        elapsed_ms: u64::MAX,
        ..open
    });
    let bytes = session.record().encode().unwrap().into_bytes();
    let restored = Record::decode(open.book, 7, &bytes).unwrap();
    assert_eq!(&restored, session.record());
    assert_eq!(restored.active_ms(), u64::MAX);
    assert!(Record::decode(other, 7, &bytes).is_none());
    assert!(Record::decode(open.book, 8, &bytes).is_none());
    for end in 0..bytes.len() {
        assert!(Record::decode(open.book, 7, &bytes[..end]).is_none());
    }
    let mut changed = bytes;
    // Corrupt the last digit of the duration while leaving valid ASCII fields.
    let last_digit = changed.len() - 11;
    changed[last_digit] ^= 1;
    assert!(Record::decode(open.book, 7, &changed).is_none());
}

#[test]
fn movement_while_hidden_or_asleep_is_not_a_deliberate_visible_turn() {
    let open = trace().next().unwrap();
    let mut session = Session::start(1, open, IDLE_MS).unwrap();
    for (elapsed_ms, cause, offset) in [
        (1, Hidden, 0),
        (3, Turn, 1),
        (4, Shown, 1),
        (5, Suspend, 1),
        (7, Turn, 2),
        (9, Resume, 2),
        (10, Jump, 3),
        (11, Reflow, 4),
        (12, Close, 4),
    ] {
        let mut event = Event {
            cause,
            elapsed_ms,
            ..open
        };
        event.position.byte_offset = offset;
        session.apply(event);
    }
    assert_eq!(session.record().active_ms(), 5);
    assert_eq!(session.record().turns(), 0);
}
