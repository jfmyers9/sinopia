//! Exercise the desktop book-opening adapter without a native window.
use crate::{
    library::reader::Options,
    progress::statistics::Statistics,
    typography::{Overrides, Typography},
    window::Shortcut,
};
use sinopia_core::{
    EpubLimits, Frame, PixelFormat, ProgressStore,
    controls::{Cause, Change, Command::*},
};
use sinopia_statistics::FileStore;
use sinopia_storage::FileProgressStore;
use std::{env, fs, time::SystemTime};

#[test]
fn switching_books_restores_layout_passage_and_history_after_restart() {
    for (w, h) in [(480, 800), (800, 480)] {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("sinopia-switch-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut frame = Frame::with_format(w, h, PixelFormat::Mono1, 48_000).unwrap();
        let mut books = [dir.join("story.txt"), dir.join("story.epub")];
        fs::write(
            &books[0],
            include_bytes!("../tests/fixtures/the-tide-clock.txt"),
        )
        .unwrap();
        fs::write(
            &books[1],
            include_bytes!("../tests/fixtures/the-tide-clock.epub"),
        )
        .unwrap();
        let progress = dir.join("progress");
        let history = dir.join("history");
        let mut saved = Vec::new();

        for restart in [false, true] {
            let types = Typography::load(
                &frame,
                24,
                Overrides {
                    per_book: true,
                    ..Default::default()
                },
                Some(dir.join("settings")),
            )
            .unwrap();
            let options = Options {
                typography: &types,
                limits: EpubLimits::default(),
            };
            for (i, path) in books.iter().enumerate() {
                let (id, mut view) = options
                    .open(
                        path,
                        &frame,
                        Some(FileProgressStore::new(&progress)),
                        || None,
                        Statistics::new(Some(history.clone())),
                    )
                    .unwrap();
                view.lifecycle(Cause::Open);
                if !restart {
                    assert_eq!(view.command(Menu, &frame), Change::Opened);
                    view.command(if i == 0 { Right } else { Left }, &frame);
                    if i == 0 {
                        // Only this book switches to Sans with custom spacing.
                        for key in [Down, Right, Down, Left, Down, Right] {
                            assert_eq!(view.command(key, &frame), Change::Redraw);
                        }
                    }
                    assert_eq!(view.command(Select, &frame), Change::Reflow);
                    assert_eq!(view.command(Right, &frame), Change::Turned);
                }
                view.draw(&mut frame);
                let page = frame.pixels().to_vec();
                let position = FileProgressStore::new(&progress).load(id).unwrap().unwrap();
                if restart {
                    // Single-file --page 2 must agree with one turn in directory mode.
                    if i == 0 {
                        let (font, style) = types.layout();
                        let reader = sinopia_core::TextReader::new(
                            fs::read_to_string(path).unwrap(),
                            font,
                            &frame,
                            style,
                        )
                        .unwrap();
                        let screen = crate::open_screen(reader, &types, Some(2)).unwrap();
                        assert_eq!(screen.size(), 25);
                        assert_eq!(screen.settings().font, 1);
                        assert_eq!(screen.settings().style.margin, 29);
                        assert_eq!(screen.settings().style.line_gap, 7);
                        assert_eq!(screen.anchor(), position);
                    }
                    let (book, anchor, pixels) = &saved[i];
                    assert_eq!(&id, book);
                    assert_eq!(&position, anchor);
                    assert!(&page == pixels, "layout or passage changed on restart");
                } else {
                    saved.push((id, position, page.clone()));
                }
                assert_eq!(view.shortcut(Shortcut::Statistics, &frame), Change::Opened);
                view.draw(&mut frame);
                assert!(frame.pixels() != page);
                assert_eq!(view.command(Back, &frame), Change::Closed);
                view.draw(&mut frame);
                assert!(frame.pixels() == page);
                view.lifecycle(Cause::Close);
                let (records, skipped) = FileStore::new(&history).load(id).unwrap();
                assert_eq!(skipped, 0);
                let totals = records.totals(None);
                assert_eq!(totals.turns, 1);
                assert_eq!(totals.sessions, if restart { 2 } else { 1 });
            }
            if !restart {
                let renamed = dir.join("renamed.epub");
                fs::rename(&books[1], &renamed).unwrap();
                books[1] = renamed;
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
