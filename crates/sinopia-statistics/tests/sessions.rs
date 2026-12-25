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
fn automatic_time_corrections_during_a_suspended_retry_never_earn_reading_time() {
    let open = trace().next().unwrap();
    let mut session = Session::start(1, open, IDLE_MS).unwrap();
    // The first check fails to get a date. During the retry the date
    // becomes available, then moves backwards while approval is pending.
    for (elapsed_ms, cause, day) in [
        (1_500, Suspend, None),
        (60_000, Clock, None),
        (61_000, Resume, None),
        (61_250, Suspend, None),
        (70_000, Clock, Some(23_000)),
        (80_000, Clock, Some(20_000)),
        (900_000, Resume, Some(20_000)),
    ] {
        session.apply(Event {
            elapsed_ms,
            cause,
            day,
            ..open
        });
    }
    assert_eq!(session.record().active_ms(), 1_750);
    assert_eq!(session.record().position(), open.position);
    assert_eq!(session.record().turns(), 0);

    let mut next = Event {
        elapsed_ms: 902_000,
        cause: Turn,
        day: Some(20_000),
        ..open
    };
    next.position.byte_offset += 100;
    session.apply(next);
    let mut history = History::new(open.book);
    history.insert(session.record());
    let totals = history.totals(Some(20_000));
    assert_eq!((totals.sessions, totals.turns), (1, 1));
    assert_eq!(totals.active_ms, 3_750);
    assert_eq!(totals.undated_ms, 1_750);
    assert_eq!(totals.today_ms, Some(2_000));
    assert_eq!(history.totals(Some(23_000)).today_ms, Some(0));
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

#[test]
fn last_seven_days_include_both_ends_and_only_dated_time_for_this_book() {
    let open = trace().next().unwrap();
    let mut history = History::new(open.book);
    assert!(history.last_seven_days(None).is_none());
    assert!(history.last_seven_days(Some(i32::MIN)).is_none());
    let empty = history.last_seven_days(Some(2)).unwrap();
    assert_eq!(empty.map(|d| d.day), [2, 1, 0, -1, -2, -3, -4]);
    assert_eq!(empty.map(|d| d.active_ms), [0; 7]);

    for (day, elapsed_ms) in [
        (Some(-5), 1),
        (Some(-4), 2),
        (Some(0), 4),
        (Some(2), 8),
        (Some(2), 16),
        (Some(3), 32),
        (None, 64),
    ] {
        let mut session =
            Session::start(history.next_id().unwrap(), Event { day, ..open }, IDLE_MS).unwrap();
        session.apply(Event {
            cause: Close,
            day,
            elapsed_ms,
            ..open
        });
        assert!(history.insert(session.record()));
        assert!(!history.insert(session.record()));
    }
    let other = Event {
        book: second_book(),
        day: Some(2),
        ..open
    };
    let mut foreign = Session::start(8, other, IDLE_MS).unwrap();
    foreign.apply(Event {
        cause: Close,
        elapsed_ms: 100,
        ..other
    });
    assert!(!history.insert(foreign.record()));
    assert!(!history.aggregate(Some(2)).push(foreign.record()));

    let week = history.last_seven_days(Some(2)).unwrap();
    assert_eq!(week.map(|d| d.active_ms), [24, 0, 4, 0, 0, 0, 2]);
    let totals = history.totals(Some(2));
    assert_eq!(totals.today_ms, Some(week[0].active_ms));
    assert_eq!(totals.active_ms, 127);
    assert_eq!(totals.undated_ms, 64);
    assert_eq!(
        history
            .last_seven_days(Some(3))
            .unwrap()
            .map(|d| d.active_ms),
        [32, 24, 0, 4, 0, 0, 0]
    );
    assert!(history.last_seven_days(None).is_none());
}

#[test]
fn last_seven_days_preserve_the_idle_cap_across_midnight_and_checkpoint_replay() {
    let open = Event {
        day: Some(50),
        ..trace().next().unwrap()
    };
    let mut session = Session::start(1, open, 1000).unwrap();
    let mut history = History::new(open.book);
    let midnight = Event {
        day: Some(51),
        elapsed_ms: 750,
        cause: Clock,
        ..open
    };
    session.apply(midnight);
    let before = session.record().clone();
    history.insert(&before);
    session.apply(Event {
        cause: Close,
        elapsed_ms: 3000,
        ..midnight
    });
    assert!(history.insert(session.record()));
    assert!(!history.insert(&before));
    assert_eq!(
        history
            .last_seven_days(Some(51))
            .unwrap()
            .map(|d| d.active_ms),
        [250, 750, 0, 0, 0, 0, 0]
    );
}

#[test]
fn shared_events_preserve_the_anchor_and_cause_with_a_separate_calendar() {
    use core::time::Duration;
    use sinopia_core::controls::{Cause as ReaderCause, ReadingEvent};

    let sample = trace().nth(1).unwrap();
    for (cause, expected) in [
        (ReaderCause::Open, Open),
        (ReaderCause::Turn, Turn),
        (ReaderCause::Jump, Jump),
        (ReaderCause::Reflow, Reflow),
        (ReaderCause::Hidden, Hidden),
        (ReaderCause::Shown, Shown),
        (ReaderCause::Suspend, Suspend),
        (ReaderCause::Resume, Resume),
        (ReaderCause::Close, Close),
    ] {
        let reading = ReadingEvent {
            book: sample.book,
            position: sample.position,
            elapsed: Duration::from_micros(1_234_999),
            cause,
        };
        let event = Event::from_reading_event(reading, Some(-1));
        assert_eq!(event.book, sample.book);
        assert_eq!(event.position, sample.position);
        assert_eq!(event.elapsed_ms, 1234);
        assert_eq!(event.day, Some(-1));
        assert_eq!(event.cause, expected);
    }

    let undated = Event::from_reading_event(
        ReadingEvent {
            book: sample.book,
            position: sample.position,
            elapsed: Duration::MAX,
            cause: ReaderCause::Close,
        },
        None,
    );
    assert_eq!(undated.elapsed_ms, u64::MAX);
    assert_eq!(undated.day, None);
}
