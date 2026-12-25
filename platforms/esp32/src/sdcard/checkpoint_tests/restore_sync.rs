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

#[cfg(unix)]
#[test]
fn repeated_restores_release_the_candidate_before_rollback() {
    // Restrict only the child. The optimized test also runs the real EPUB
    // decoder and rendering on a 96 KiB host stack.
    if std::env::var_os("SINOPIA_RESTORE_LIMITED").is_none() {
        let mut child = std::process::Command::new("sh");
        if !cfg!(debug_assertions) {
            child.env("RUST_MIN_STACK", "98304");
        }
        let status = child
            .args(["-c", "ulimit -n 16 && exec \"$@\"", "restore"])
            .arg(std::env::current_exe().unwrap())
            .args(["restore_sync::repeated_restores_release", "--nocapture"])
            .env("SINOPIA_RESTORE_LIMITED", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }

    struct BusyPanel<'a> {
        path: &'a Path,
        held: Vec<fs::File>,
        rollback: Option<u32>,
    }

    impl Display for BusyPanel<'_> {
        type Error = io::Error;

        fn present(&mut self, frame: &Frame) -> io::Result<()> {
            if self.held.is_empty() {
                // Let the refresh succeed with no descriptor left for the
                // final progress check. Keep the pressure through rollback.
                while let Ok(file) = fs::File::open(self.path) {
                    self.held.push(file);
                    assert!(self.held.len() < 16);
                }
                assert!(!self.held.is_empty());
            } else {
                // Repainting the old page must no longer pin the candidate.
                let _available = fs::File::open(self.path)?;
                self.rollback = Some(checksum(frame));
            }
            Ok(())
        }
    }

    let (card, mut frame, mut panel) = fixture();
    // Both target chapters are deflated and longer than a decoder window.
    let path = card.0.join("clock.epub");
    let expanded = card.0.join("expanded.epub");
    card::rewrite_epub(
        &path,
        &expanded,
        "</body>",
        &format!("<p>{}</p></body>", "sail ".repeat(14_000)),
    );
    fs::rename(expanded, path).unwrap();
    let mut session = shelf(&card.0, &mut frame, &mut panel);
    press(&mut session, &mut frame, &mut panel, &[Middle]);
    let save = card
        .0
        .join(format!("Sinopia/{}.position", session.reader().book_id()));
    let mut previous = session.displayed().unwrap();
    let mut capacity = None;
    for round in 0..=8 {
        let target = ReadingPosition {
            chapter: Some(1 + round % 2),
            byte_offset: 20_000,
        };
        session.suspend_reading();
        if round > 0 {
            let page = panel.crc;
            let mut busy = BusyPanel {
                path: &save,
                held: Vec::new(),
                rollback: None,
            };
            assert!(
                session
                    .restore_sync(&mut frame, &mut busy, previous, target)
                    .is_err()
            );
            assert_eq!(busy.rollback, Some(page));
            let count = busy.held.len();
            assert_eq!(*capacity.get_or_insert(count), count);
            drop(busy);
            assert_eq!(session.displayed(), Some(previous));
            assert_eq!(fs::read_to_string(&save).unwrap(), record::encode(previous));
        }
        session
            .restore_sync(&mut frame, &mut panel, previous, target)
            .unwrap();
        assert_eq!(session.displayed(), Some(target));
        assert_eq!(fs::read_to_string(&save).unwrap(), record::encode(target));
        previous = target;
    }
    assert_eq!(session.tools().totals().turns, 0);
    drop(session);
    let page = panel.crc;
    let mut app = App::open(&card.0, frame).unwrap();
    app.start(&mut panel).unwrap();
    assert_eq!(app.session().displayed(), Some(previous));
    assert_eq!(panel.crc, page);
}
