use super::*;
use alloc::vec::Vec;
use sinopia_core::ReadingPosition;

const TARGET: ReadingPosition = ReadingPosition {
    chapter: Some(2),
    byte_offset: 4,
};

// Check the durable record at the moment the panel gets the new frame.
struct Watch<'a> {
    path: &'a Path,
    old: ReadingPosition,
    frames: Vec<u32>,
}

impl Display for Watch<'_> {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(fs::read_to_string(self.path)?, record::encode(self.old));
        self.frames.push(checksum(frame));
        Ok(())
    }
}

#[test]
fn presents_before_saving_and_cold_opens_the_exact_interior_byte_without_a_turn() {
    let (card, mut frame, mut panel) = fixture();
    let mut session = shelf(&card.0, &mut frame, &mut panel);
    press(
        &mut session,
        &mut frame,
        &mut panel,
        &[Middle, NEXT, Middle, NEXT, Middle],
    );
    let settings = session.screen().settings();
    let id = session.reader().book_id();
    let old = session.displayed().unwrap();
    let path = card.0.join(format!("Sinopia/{id}.position"));
    session.suspend_reading();
    let turns = session.tools().totals().turns;
    let mut watch = Watch {
        path: &path,
        old,
        frames: Vec::new(),
    };
    session
        .restore_sync(&mut frame, &mut watch, old, TARGET)
        .unwrap();
    let page = checksum(&frame);
    assert_ne!(page, panel.crc);
    assert_eq!(watch.frames, [page]);
    assert_eq!(session.screen().settings(), settings);
    assert_eq!(session.displayed(), Some(TARGET));
    assert!(session.reader().page_text().contains("The Other Key"));
    assert!(session.policy.visible());
    assert_eq!(session.tools().totals().turns, turns);
    assert_eq!(fs::read_to_string(&path).unwrap(), record::encode(TARGET));
    assert_eq!(
        fs::read_to_string(path.with_extension("bak")).unwrap(),
        record::encode(old)
    );
    drop(session);

    let mut app = App::open(&card.0, frame).unwrap();
    app.start(&mut panel).unwrap();
    assert_eq!(app.session().displayed(), Some(TARGET));
    assert_eq!(panel.crc, page);
}

#[test]
fn display_or_fat_failure_retains_page_and_never_queues_a_remote_save() {
    let (card, mut frame, mut panel) = fixture();
    let mut session = shelf(&card.0, &mut frame, &mut panel);
    press(&mut session, &mut frame, &mut panel, &[Middle, NEXT]);
    let id = session.reader().book_id();
    let old = session.displayed().unwrap();
    let path = card.0.join(format!("Sinopia/{id}.position"));
    let page = panel.crc;
    session.suspend_reading();
    let turns = session.tools().totals().turns;

    panel.reject = true;
    assert!(
        session
            .restore_sync(&mut frame, &mut panel, old, TARGET)
            .is_err()
    );
    assert_eq!(checksum(&frame), page);
    assert_eq!(session.displayed(), Some(old));
    assert!(!session.policy.accepts_input());
    assert!(!path.with_extension("bak").exists());

    let mut watch = Watch {
        path: &path,
        old,
        frames: Vec::new(),
    };
    let staged = path.with_extension("new");
    fs::create_dir(&staged).unwrap();
    assert!(
        session
            .restore_sync(&mut frame, &mut watch, old, TARGET)
            .is_err()
    );
    assert_eq!(watch.frames.len(), 2);
    assert_ne!(watch.frames[0], page);
    assert_eq!(watch.frames[1], page);
    assert_eq!(checksum(&frame), page);
    assert_eq!(session.screen().anchor(), old);
    assert_eq!(session.displayed(), Some(old));
    assert!(!session.policy.accepts_input());
    assert_eq!(session.tools().totals().turns, turns);
    fs::remove_dir(staged).unwrap();
    session.checkpoint().unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), record::encode(old));
    assert!(!path.with_extension("bak").exists());
    drop(session);

    panel.reject = false;
    let mut app = App::open(&card.0, frame).unwrap();
    app.start(&mut panel).unwrap();
    assert_eq!(app.session().displayed(), Some(old));
    assert_eq!(panel.crc, page);
}

#[test]
fn rejects_stale_review_invalid_target_and_replaced_epub_without_presenting() {
    let (card, mut frame, mut panel) = fixture();
    let mut session = shelf(&card.0, &mut frame, &mut panel);
    press(&mut session, &mut frame, &mut panel, &[Middle, NEXT]);
    let id = session.reader().book_id();
    let old = session.displayed().unwrap();
    let path = card.0.join(format!("Sinopia/{id}.position"));
    let mut watch = Watch {
        path: &path,
        old,
        frames: Vec::new(),
    };
    assert!(
        session
            .restore_sync(&mut frame, &mut watch, old, TARGET)
            .is_err()
    );
    session.suspend_reading();
    let stale = ReadingPosition {
        byte_offset: old.byte_offset + 1,
        ..old
    };
    assert!(
        session
            .restore_sync(&mut frame, &mut watch, stale, TARGET)
            .is_err()
    );
    let reader = session.reader();
    let quote = reader.page_text().find(|ch: char| !ch.is_ascii()).unwrap();
    for target in [
        ReadingPosition {
            byte_offset: (reader.page_range().start + quote + 1) as u64,
            ..old
        },
        ReadingPosition {
            chapter: None,
            ..TARGET
        },
        ReadingPosition {
            chapter: Some(3),
            ..TARGET
        },
        ReadingPosition {
            byte_offset: 100_000,
            ..TARGET
        },
        ReadingPosition {
            byte_offset: u64::MAX,
            ..TARGET
        },
    ] {
        assert!(
            session
                .restore_sync(&mut frame, &mut watch, old, target)
                .is_err()
        );
    }
    let original = card.0.join("clock.epub");
    let replacement = card.0.join("new.epub");
    another_epub(&original, &replacement);
    fs::rename(replacement, original).unwrap();
    assert!(
        session
            .restore_sync(&mut frame, &mut watch, old, TARGET)
            .is_err()
    );
    assert!(watch.frames.is_empty());
    assert_eq!(session.displayed(), Some(old));
    assert_eq!(checksum(&frame), panel.crc);
    assert_eq!(fs::read_to_string(&path).unwrap(), record::encode(old));
}

#[test]
fn refuses_to_overwrite_a_record_changed_during_refresh() {
    struct ChangedCard<'a>(&'a Path, Option<ReadingPosition>);
    impl Display for ChangedCard<'_> {
        type Error = io::Error;

        fn present(&mut self, _: &Frame) -> io::Result<()> {
            if let Some(position) = self.1.take() {
                fs::write(self.0, record::encode(position))?;
            }
            Ok(())
        }
    }

    let (card, mut frame, mut panel) = fixture();
    let mut session = shelf(&card.0, &mut frame, &mut panel);
    press(&mut session, &mut frame, &mut panel, &[Middle]);
    let first = session.displayed().unwrap();
    press(&mut session, &mut frame, &mut panel, &[NEXT]);
    let id = session.reader().book_id();
    let old = session.displayed().unwrap();
    let path = card.0.join(format!("Sinopia/{id}.position"));
    session.suspend_reading();
    let mut change = ChangedCard(&path, Some(first));
    assert!(
        session
            .restore_sync(&mut frame, &mut change, old, TARGET)
            .is_err()
    );
    assert_ne!(old, first);
    assert_eq!(session.displayed(), Some(old));
    assert_eq!(checksum(&frame), panel.crc);
    assert_eq!(fs::read_to_string(&path).unwrap(), record::encode(first));
    assert!(!path.with_extension("bak").exists());
}

#[test]
fn first_save_and_later_restore_supersede_a_failed_local_turn() {
    let (card, mut frame, mut panel) = fixture();
    let mut session = shelf(&card.0, &mut frame, &mut panel);
    press(&mut session, &mut frame, &mut panel, &[Middle]);
    let first = session.displayed().unwrap();
    let id = session.reader().book_id();
    let path = card.0.join(format!("Sinopia/{id}.position"));
    assert!(!path.exists());
    let same_page = ReadingPosition {
        byte_offset: 4,
        ..first
    };
    let page = panel.crc;
    session.suspend_reading();
    session
        .restore_sync(&mut frame, &mut panel, first, same_page)
        .unwrap();
    assert_eq!(panel.crc, page);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        record::encode(same_page)
    );

    let staged = path.with_extension("new");
    fs::create_dir(&staged).unwrap();
    press(&mut session, &mut frame, &mut panel, &[NEXT]);
    let old = session.displayed().unwrap();
    assert_ne!(old, same_page);
    assert_eq!(session.pending.position, Some(old));
    session.suspend_reading();
    fs::remove_dir(staged).unwrap();
    session
        .restore_sync(&mut frame, &mut panel, old, TARGET)
        .unwrap();
    session.suspend_reading();
    session.checkpoint().unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), record::encode(TARGET));
}
