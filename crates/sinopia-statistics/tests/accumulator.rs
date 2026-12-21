mod common;

use common::{IDLE_MS, trace};
use sinopia_statistics::{Accumulator, Cause, Day, Event, History, Record, Session, Totals};

fn checkpoint(open: Event, id: u64, day: Option<Day>, ms: u64, cause: Cause) -> Session {
    let start = Event { day, ..open };
    let mut session = Session::start(id, start, u64::MAX).unwrap();
    session.apply(Event {
        cause,
        elapsed_ms: ms,
        ..start
    });
    session
}

#[test]
fn large_ordered_stream_and_full_replay_use_fixed_state() {
    let open = trace().next().unwrap();
    let mut aggregate = Accumulator::new(open.book, Some(0));
    let mut history = History::new(open.book);
    assert!(size_of::<Accumulator>() <= 256);
    assert!(!std::mem::needs_drop::<Accumulator>());

    // Ten sessions per cycle: undated, tomorrow, today, ... seven days ago.
    // Keep only the first 100 cycles in the reference History.
    for replay in [false, true] {
        for id in 1..=100_000 {
            let n = id % 10;
            let day = (n != 0).then_some(2 - n as Day);
            let mut session = Session::start(id, Event { day, ..open }, IDLE_MS).unwrap();
            let mut turn = Event {
                day,
                cause: Cause::Turn,
                elapsed_ms: n + 1,
                ..open
            };
            turn.position.byte_offset += 1;
            session.apply(turn);
            assert_eq!(aggregate.push(session.record()), !replay);
            session.apply(Event {
                cause: Cause::Close,
                ..turn
            });
            assert_eq!(aggregate.push(session.record()), !replay);
            if !replay && id <= 1000 {
                history.insert(session.record());
                if id == 1000 {
                    assert_eq!(aggregate.totals(), history.totals(Some(0)));
                    assert_eq!(
                        aggregate.last_seven_days(),
                        history.last_seven_days(Some(0))
                    );
                }
            }
        }
        // Independent arithmetic oracle, since History also uses the fold.
        assert_eq!(
            aggregate.totals(),
            Totals {
                sessions: 100_000,
                turns: 100_000,
                active_ms: 550_000,
                undated_ms: 10_000,
                today_ms: Some(30_000),
            }
        );
        assert_eq!(
            aggregate.last_seven_days().unwrap().map(|d| d.active_ms),
            [30_000, 40_000, 50_000, 60_000, 70_000, 80_000, 90_000]
        );
    }
}

#[test]
fn replacing_the_latest_checkpoint_recovers_from_saturation_and_relabels_time() {
    let open = trace().next().unwrap();
    let mut fold = Accumulator::new(open.book, Some(42));
    let first = checkpoint(open, 0, Some(42), 50, Cause::Close);
    let old = checkpoint(open, 8, Some(42), u64::MAX, Cause::Suspend);
    assert!(fold.push(first.record()));
    assert!(fold.push(old.record()));
    assert_eq!(fold.totals().active_ms, u64::MAX);
    assert_eq!(fold.last_seven_days().unwrap()[0].active_ms, u64::MAX);

    let mut correction = checkpoint(open, 8, Some(41), 20, Cause::Clock);
    assert!(!fold.push(correction.record())); // equal revision
    correction.apply(Event {
        cause: Cause::Close,
        elapsed_ms: 20,
        ..open
    });
    assert!(fold.push(correction.record()));
    assert!(!fold.push(old.record()));
    assert!(!fold.push(correction.record()));
    assert_eq!(fold.totals().sessions, 2);
    assert_eq!(fold.totals().active_ms, 70);
    assert_eq!(
        fold.last_seven_days().unwrap().map(|d| d.active_ms),
        [50, 20, 0, 0, 0, 0, 0]
    );

    let mut later = checkpoint(open, 8, None, 60, Cause::Clock);
    for _ in 0..2 {
        later.apply(Event {
            cause: Cause::Clock,
            elapsed_ms: 70,
            ..open
        });
    }
    assert!(!fold.push(later.record())); // a closed session stays closed
    assert_eq!(fold.totals().active_ms, 70);
}

#[test]
fn late_corrections_require_rebuilding_in_id_order() {
    let open = trace().next().unwrap();
    let mut first = checkpoint(open, 4, Some(0), 10, Cause::Clock);
    let last = checkpoint(open, 10, Some(0), 20, Cause::Close);
    let mut history = History::new(open.book);
    assert!(history.insert(last.record()));
    assert!(history.insert(first.record()));
    let mut old = history.aggregate(Some(0));
    first.apply(Event {
        cause: Cause::Close,
        elapsed_ms: 15,
        ..open
    });
    assert!(!old.push(first.record()));
    assert_eq!(old.totals().active_ms, 30);
    assert!(history.insert(first.record()));
    let rebuilt = history.aggregate(Some(0));
    assert_eq!(rebuilt.totals().active_ms, 35);
    assert_eq!(rebuilt.totals().sessions, 2);
}

#[test]
fn calendar_limits_do_not_wrap_or_confuse_undated_time_with_today() {
    let open = trace().next().unwrap();
    let mut history = History::new(open.book);
    for (date, ms) in [
        (Some(Day::MIN), 1),
        (Some(Day::MAX), 2),
        (None, 4),
        (Some(0), 8),
    ] {
        let session = checkpoint(open, ms, date, ms, Cause::Close);
        history.insert(session.record());
    }
    for (today, expected) in [
        (None, None),
        (Some(Day::MIN), Some(1)),
        (Some(Day::MIN + 5), Some(0)),
        (Some(Day::MIN + 6), Some(0)),
        (Some(Day::MAX), Some(2)),
        (Some(0), Some(8)),
    ] {
        let folded = history.aggregate(today);
        assert_eq!(
            folded.totals(),
            Totals {
                sessions: 4,
                turns: 0,
                active_ms: 15,
                today_ms: expected,
                undated_ms: 4
            }
        );
        if let Some(days) = folded.last_seven_days() {
            let today = today.unwrap();
            assert_eq!(days[0].day, today);
            assert_eq!(days[6].day, today - 6);
            assert_eq!(days[0].active_ms, expected.unwrap());
            assert_eq!(days[6].active_ms, u64::from(today == Day::MIN + 6));
        } else {
            assert!(today.is_none_or(|d| d < Day::MIN + 6));
        }
    }
}

#[test]
fn unchanged_v1_checkpoint_with_several_dates_folds_once() {
    let book = trace().next().unwrap().book;
    let bytes = b"1 9ad7e5a436520384 17 6 true 1 100 1 -:15 -2:30 -1:90 0:10 29c991f4\n";
    let record = Record::decode(book, 17, bytes).unwrap();
    assert_eq!(record.encode().unwrap().as_bytes(), bytes);
    let mut fold = Accumulator::new(book, Some(0));
    assert!(fold.push(&record));
    assert!(!fold.push(&record));
    assert_eq!(
        fold.totals(),
        Totals {
            sessions: 1,
            turns: 1,
            active_ms: 145,
            undated_ms: 15,
            today_ms: Some(10)
        }
    );
    assert_eq!(
        fold.last_seven_days().unwrap().map(|d| d.active_ms),
        [10, 90, 30, 0, 0, 0, 0]
    );
}
