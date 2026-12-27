//! A clean, flat Mac profile round trip through the application's own stores.
use super::*;
use crate::{
    backup::{self, Roots},
    notebook::{Color, Entry, Notebook},
};
use sinopia_core::{ProgressStore, Publication, ReadingPosition};
use sinopia_device::annotations;
use sinopia_statistics::{Cause, Event, FileStore, Session};
use std::sync::atomic::AtomicBool;

#[test]
fn restore_real_reader_state_and_reopen_without_service_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Books");
    let watched = dir.path().join("Extra");
    fs::create_dir(&folder).unwrap();
    fs::create_dir(&watched).unwrap();
    let bytes = &include_bytes!("../../../tests/fixtures/the-tide-clock.epub")[..];
    fs::write(folder.join("Tide.epub"), bytes).unwrap();
    let id = Publication::open(bytes).unwrap().book_id();
    let flat = |name: &str| Roots::new(dir.path().join(name), dir.path().join(name));
    let src = flat("Original");
    let dest = flat("Fresh");
    let at = ReadingPosition {
        chapter: Some(0),
        byte_offset: 54,
    };
    FileProgressStore::new(&src.progress).save(id, at).unwrap();
    let mut book = Notebook::load(&src.progress, id).unwrap();
    for (offset, note, color, shared) in [
        (54, "private ✎", Color::Green, false),
        (100, "share caption only", Color::Pink, true),
    ] {
        book.add(Entry {
            mark: annotations::Mark {
                start: ReadingPosition {
                    byte_offset: offset,
                    ..at
                },
                end: Some(offset + 5),
                excerpt: "Clock".into(),
            },
            quote: "Clock".into(),
            note: note.into(),
            color,
            shared,
        })
        .unwrap();
    }
    for flag in [Mark::Favourite, Mark::Finished] {
        marks::Marks::default()
            .toggle(&src.state, flag, id, None)
            .unwrap();
    }
    collections::Collections::default()
        .edit(Some(&src.state), |c| {
            let idx = c.create("By the sea")?;
            c.toggle(idx, id, None)
        })
        .unwrap();
    state::save_library_dir(&src.settings, &folder).unwrap();
    let sources = sources::Sources::default()
        .edited(sources::Edit::Watch(watched), Some(&src.state), &folder)
        .unwrap()
        .edited(sources::Edit::ToggleSubfolders, Some(&src.state), &folder)
        .unwrap();
    fs::write(src.settings.join("typography-v1"), "26 15 3\n").unwrap();
    #[cfg(target_os = "macos")]
    crate::launcher::resume::set_enabled(Some(&src.settings), true).unwrap();
    let open = Event {
        book: id,
        position: at,
        elapsed_ms: 0,
        day: Some(20450),
        cause: Cause::Open,
    };
    let mut session = Session::start(1, open, 300_000).unwrap();
    session.apply(Event {
        position: ReadingPosition {
            byte_offset: 100,
            ..at
        },
        elapsed_ms: 1500,
        cause: Cause::Turn,
        ..open
    });
    session.apply(Event {
        elapsed_ms: 2500,
        cause: Cause::Close,
        ..open
    });
    FileStore::new(src.statistics.as_ref().unwrap())
        .save(session.record())
        .unwrap();
    let secret = b"sentinel-never-export";
    for name in [
        "koreader-sync.conf",
        "opds.url",
        "progress/reader.pending-sync-v1",
    ] {
        fs::write(src.settings.join(name), secret).unwrap();
    }
    let run = AtomicBool::new(false);
    let archive = dir.path().join("Reader.sinopia-backup");
    let report = backup::create(&src, &archive, &run).unwrap();
    assert!(report.skipped >= 3);
    let counts = report.contents;
    assert_eq!(
        (
            counts.positions,
            counts.notebooks,
            counts.marks,
            counts.history
        ),
        (1, 1, 1, 1)
    );
    assert!(counts.library >= 5 && counts.preferences >= 1);
    assert!(
        !fs::read(&archive)
            .unwrap()
            .windows(secret.len())
            .any(|s| s == secret)
    );
    let plan = backup::preview(&dest, &archive, &run).unwrap();
    assert!(!dest.state.exists());
    assert_eq!(plan.summary, report);
    plan.apply(&run).unwrap();
    assert_eq!(
        FileProgressStore::new(&dest.progress).load(id).unwrap(),
        Some(at)
    );
    assert_eq!(
        Notebook::load(&dest.progress, id).unwrap().entries(),
        book.entries()
    );
    assert_eq!(
        annotations::Marks::load(&dest.progress, id)
            .unwrap()
            .entries(),
        &[book.entries()[1].mark.clone()]
    );
    for flag in [Mark::Favourite, Mark::Finished] {
        assert!(
            marks::Marks::load(&dest.state, flag)
                .unwrap()
                .key(Some(id), None)
                .is_some()
        );
    }
    let loaded = collections::Collections::load(&dest.state).unwrap();
    assert_eq!(loaded.entries()[0].name(), "By the sea");
    assert!(loaded.entries()[0].contains(id));
    assert_eq!(
        sources::Sources::load(Some(&dest.state), &folder).unwrap(),
        sources
    );
    assert_eq!(state::load_library_dir(&dest.settings).unwrap(), folder);
    let fonts = Typography::load(
        &Frame::new(480, 800, 384000).unwrap(),
        24,
        Default::default(),
        Some(dest.settings.clone()),
    )
    .unwrap();
    assert_eq!(fonts.layout().1.font_size, 26);
    #[cfg(target_os = "macos")]
    assert!(crate::launcher::resume::enabled(Some(&dest.settings)));
    let (history, errors) = FileStore::new(dest.statistics.unwrap()).load(id).unwrap();
    assert_eq!(errors, 0);
    assert_eq!(history.records().next().unwrap(), session.record());
}
