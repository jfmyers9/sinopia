//! Time and turn accounting during confirmed transfers on a disposable card.
use super::*;

pub(super) struct Review {
    pub book: BookId,
    pub local: ReadingPosition,
    pub action: Transfer,
    pub completion: Outcome,
}

const POLL: Action = Action::Reader(Poll);
pub(super) const SEND_POLLS: usize = 800;

fn send(reader: &mut Reader<'_>, panel: &mut Panel, host: &mut Script, input: Action) {
    assert!(!reader.step(panel, input, host).unwrap());
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum SendResult {
    Cancel,
    Unverified,
    Published,
}

impl SendResult {
    pub(super) fn review(self, book: BookId, local: ReadingPosition) -> Review {
        Review {
            book,
            local,
            action: Transfer::SetNow,
            completion: match self {
                Self::Unverified => Outcome::Unverified,
                // Cancel races a potentially successful publication.
                Self::Cancel | Self::Published => Outcome::Published,
            },
        }
    }

    pub(super) fn confirm(self, reader: &mut Reader<'_>, panel: &mut Panel, host: &mut Script) {
        let paused = reader.app().session().tools().totals();
        let local = reader.app().session().displayed().unwrap();
        // Select Send, then move off Cancel and explicitly confirm.
        for input in [NEXT, NEXT, SELECT, NEXT, SELECT] {
            assert_eq!(host.upload(), Some(Transfer::SetNow));
            assert!(!reader.is_page_turn(input));
            send(reader, panel, host, input);
        }
        assert_eq!(host.upload(), None);
        assert_eq!(host.pending, Some(local));
        // A long poll sequence with a real monotonic gap. No assumptions
        // about how quickly the host renders or polls the worker.
        thread::sleep(Duration::from_millis(5));
        for _ in 0..SEND_POLLS {
            send(reader, panel, host, POLL);
            assert!(reader.loading() && reader.app().sleeping());
            assert_eq!(reader.app().session().tools().totals(), paused);
        }
        send(
            reader,
            panel,
            host,
            if self == Self::Cancel { SELECT } else { POLL },
        );
        assert!(host.pending.is_none());
        // Cancellation and an ambiguous send both require a fresh check.
        // Polls or page keys at the notice must never start another job.
        for input in [POLL, NEXT, POLL] {
            send(reader, panel, host, input);
            assert!(!reader.loading() && reader.app().sleeping());
            assert_eq!(reader.app().session().displayed(), Some(local));
            assert_eq!(reader.app().session().tools().totals(), paused);
        }
    }
}

// Restoring the first page must make a turn back to the second count even
// though it was the last pre-sync anchor.
fn compare(restore: bool) {
    let card = card::Card::new();
    fs::create_dir(card.0.join("Books")).unwrap();
    fs::write(card.0.join("Books/clock.epub"), card::EPUB).unwrap();
    let mut panel = Panel::default();
    let mut host = Script::default();
    let mut reader = Reader::open(&card.0, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    for input in [SELECT, SELECT] {
        send(&mut reader, &mut panel, &mut host, input);
    }
    let remote = reader.app().session().displayed().unwrap();
    let remote_page = panel.0;
    send(&mut reader, &mut panel, &mut host, NEXT);
    let local = reader.app().session().displayed().unwrap();
    let local_page = panel.0;
    assert_ne!(local, remote);
    assert_ne!(local_page, remote_page);
    let book = reader.app().session().reader().book_id();
    let progress = card.0.join(format!("Sinopia/{book}.position"));
    let history = card.0.join(format!("Sinopia/statistics/{book}.txt"));
    let saved = record::encode(local);
    assert_eq!(fs::read_to_string(&progress).unwrap(), saved);
    let prior = fs::read(progress.with_extension("bak")).ok();

    send(&mut reader, &mut panel, &mut host, SELECT);
    let paused = reader.app().session().tools().totals();
    assert_eq!((paused.sessions, paused.turns), (1, 1));
    let published = fs::read(&history).unwrap();
    let backup = fs::read(history.with_extension("bak")).ok();
    fill_form(&mut reader, &mut panel, &mut host);
    host.review = Some(Review {
        book,
        local,
        action: Transfer::Restore,
        completion: Outcome::Restore(remote),
    });
    host.outcome = Some(Outcome::Behind);
    send(&mut reader, &mut panel, &mut host, tap(364, 708));
    assert_eq!(host.pending, Some(local));
    for _ in 0..=PENDING {
        send(&mut reader, &mut panel, &mut host, POLL);
    }
    assert_eq!(host.upload(), Some(Transfer::SetNow));
    assert!(reader.app().sleeping() && !reader.loading());
    assert_eq!(reader.app().session().tools().totals(), paused);
    assert_eq!(fs::read_to_string(&progress).unwrap(), saved);

    if restore {
        // Choose Restore, then explicitly move off the safe default on
        // the confirmation screen. Navigation is never a reading turn.
        for input in [NEXT, SELECT, NEXT] {
            assert!(!reader.is_page_turn(input));
            send(&mut reader, &mut panel, &mut host, input);
            assert_eq!(host.upload(), Some(Transfer::SetNow));
            assert!(reader.app().sleeping() && !reader.loading());
            assert_eq!(reader.app().session().tools().totals(), paused);
        }
        send(&mut reader, &mut panel, &mut host, SELECT);
        assert_eq!(host.pending, Some(local));
        assert_eq!(host.outcome, Some(Outcome::Restore(remote)));
        thread::sleep(Duration::from_millis(3));
        for _ in 0..PENDING {
            send(&mut reader, &mut panel, &mut host, POLL);
            assert!(reader.app().sleeping() && reader.loading());
            assert_eq!(reader.app().session().displayed(), Some(local));
            assert_eq!(reader.app().session().tools().totals(), paused);
        }
        assert_eq!(fs::read_to_string(&progress).unwrap(), saved);
    }

    let resumed = Instant::now();
    // Without confirmation, Middle simply resumes the original passage.
    send(
        &mut reader,
        &mut panel,
        &mut host,
        if restore { POLL } else { SELECT },
    );
    assert!(reader.reading() && !reader.loading());
    assert!(host.pending.is_none() && host.upload().is_none());
    assert_eq!(host.cancelled, !restore);
    let session = reader.app().session();
    let expected = if restore { remote } else { local };
    assert_eq!(session.displayed(), Some(expected));
    assert_eq!(session.screen().anchor(), expected);
    assert_eq!(panel.0, if restore { remote_page } else { local_page });
    assert_eq!(
        fs::read_to_string(&progress).unwrap(),
        record::encode(expected)
    );
    assert_eq!(session.tools().totals(), paused);
    assert_eq!(fs::read(&history).unwrap(), published);
    assert_eq!(fs::read(history.with_extension("bak")).ok(), backup);
    if !restore {
        assert_eq!(fs::read(progress.with_extension("bak")).ok(), prior);
        return;
    }

    send(&mut reader, &mut panel, &mut host, NEXT);
    assert_eq!(reader.app().session().displayed(), Some(local));
    assert_eq!(panel.0, local_page);
    let after = reader.app().session().tools().totals();
    assert_eq!((after.sessions, after.turns), (1, 2));
    check_visible_time(paused.active_ms, after.active_ms, resumed);
    assert_eq!(fs::read_to_string(&progress).unwrap(), saved);
    restart(&card, reader, &mut panel, &mut host);
}

pub(super) fn restart(
    card: &card::Card,
    mut reader: Reader<'_>,
    panel: &mut Panel,
    host: &mut Script,
) {
    let local = reader.app().session().displayed().unwrap();
    let page = panel.0;
    let requests = (host.checks, host.confirmations);
    assert!(reader.step(panel, Action::Sleep, host).unwrap());
    let asleep = reader.app().session().tools().totals();
    assert_eq!((asleep.sessions, asleep.turns), (1, 2));
    drop(reader);
    let mut restart = Reader::open(&card.0, host).unwrap();
    restart.start(panel).unwrap();
    assert!(restart.reading() && !restart.loading());
    assert_eq!(panel.0, page);
    assert_eq!((host.checks, host.confirmations), requests);
    assert_eq!(restart.app().session().displayed(), Some(local));
    assert_eq!(restart.app().session().tools().totals(), asleep);
}

#[test]
fn keep_reading_releases_the_review_without_changing_the_save() {
    compare(false);
}

#[test]
fn confirmed_restore_only_counts_the_next_real_turn_and_survives_restart() {
    compare(true);
}

#[test]
fn slow_sends_require_fresh_reviews_and_never_advance_reading() {
    use SendResult::*;
    run(&[
        Exit::Send(Cancel),
        Exit::Send(Unverified),
        Exit::Send(Published),
    ]);
}
