//! Snapshot the local EPUB save on selection. This screen neither opens
//! the book to validate an anchor nor performs a sync or a repair.
use sinopia_core::{BookId, ProgressStore};
use sinopia_storage::FileProgressStore;
use std::path::Path;

pub(super) fn lines(root: &Path, book: BookId, fat: bool) -> Vec<String> {
    let store = if fat {
        FileProgressStore::on_fat(root)
    } else {
        FileProgressStore::new(root)
    };
    let mut rows = vec!["Book ID".into(), book.to_string()];
    // Read at most 65 bytes each from the primary and its FAT backup.
    // A staged .new file is never a published position.
    match store.load(book) {
        Ok(Some(position)) => {
            if let Some(chapter) = position.chapter {
                rows.push("Chapter (zero-based)".into());
                rows.push(chapter.to_string());
                rows.push("Normalized byte".into());
                let mut byte = position.byte_offset.to_string();
                // The list fits 18 decimal digits in both bundled faces.
                // Wrap extreme stored values without rounding the offset.
                if byte.len() > 18 {
                    let tail = byte.split_off(10);
                    rows.push(byte);
                    rows.push(tail);
                } else {
                    rows.push(byte);
                }
            } else {
                rows.push("Invalid EPUB save".into());
            }
        }
        Ok(None) => {
            let path = root.join(format!("{book}.position"));
            let present = match path.try_exists() {
                Ok(false) if fat => path.with_extension("bak").try_exists(),
                other => other,
            };
            let status = match present {
                Ok(false) => "No saved position",
                Ok(true) => "Damaged save",
                Err(_) => "Save unavailable",
            };
            rows.push(status.into());
        }
        Err(_) => rows.push("Save unavailable".into()),
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        shelf::{Actions, Panel, Shelf},
        typography::SANS,
    };
    use sinopia_core::{
        Frame, PixelFormat, ReadingPosition,
        controls::{Change, Command},
    };
    use sinopia_storage::library::EpubFiles;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };

    const SERIF: &[u8] = sinopia_fonts::SERIF;
    const EPUB: &[u8] = include_bytes!("../../../../examples/the-tide-clock.epub");
    const ID: &str = "00000000000000af";

    struct Root(PathBuf);

    impl Root {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "sinopia-sync-info-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn snapshot(&self) -> Vec<(PathBuf, Vec<u8>)> {
            let mut files: Vec<_> = fs::read_dir(&self.0)
                .unwrap()
                .map(|item| {
                    let path = item.unwrap().path();
                    let bytes = fs::read(&path).unwrap();
                    (path, bytes)
                })
                .collect();
            files.sort();
            files
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn fat_recovery_never_publishes_repairs_or_staged_progress() {
        let root = Root::new();
        let book = BookId::from_key(ID).unwrap();
        let path = root.0.join(format!("{book}.position"));
        let backup = path.with_extension("bak");
        let mut store = FileProgressStore::on_fat(&root.0);
        for (chapter, byte_offset) in [(0, 0), (2, 456)] {
            store
                .save(
                    book,
                    ReadingPosition {
                        chapter: Some(chapter),
                        byte_offset,
                    },
                )
                .unwrap();
        }
        fs::write(path.with_extension("new"), "2:3:789").unwrap();
        let check = |expected: &[&str]| {
            let before = root.snapshot();
            let rows = lines(&root.0, book, true);
            assert_eq!(&rows[..2], ["Book ID", ID]);
            assert_eq!(&rows[2..], expected);
            assert_eq!(root.snapshot(), before);
        };
        check(&["Chapter (zero-based)", "2", "Normalized byte", "456"]);
        fs::write(&path, [0xff; 8192]).unwrap();
        check(&["Chapter (zero-based)", "0", "Normalized byte", "0"]);
        fs::remove_file(&path).unwrap();
        check(&["Chapter (zero-based)", "0", "Normalized byte", "0"]);
        fs::write(&backup, "damaged").unwrap();
        check(&["Damaged save"]);
        fs::remove_file(&backup).unwrap();
        check(&["No saved position"]);
        for bad in ["", "2:-:1", "2:1:18446744073709551616", "2:1:2:3"] {
            fs::write(&path, bad).unwrap();
            check(&["Damaged save"]);
        }
        fs::write(&path, "1:-:7").unwrap();
        check(&["Invalid EPUB save"]);
        assert_eq!(
            lines(&path, book, true),
            ["Book ID", ID, "Save unavailable"]
        );
    }

    fn open_action(actions: &mut Actions, shelf: &mut Shelf, index: usize) {
        assert_eq!(actions.open(shelf), Change::Opened);
        for _ in 0..index {
            assert_eq!(actions.command(Command::Down, shelf), Change::Redraw);
        }
    }

    #[test]
    fn direct_actions_need_a_mounted_state_root() {
        let books = Root::new();
        fs::write(books.0.join("title.epub"), EPUB).unwrap();
        let shelf = Shelf::open(&books.0, None).unwrap();
        let id = shelf.selected().unwrap().id.unwrap();
        let mut actions = Actions::default();
        assert_eq!(actions.sync_info(id), ["No storage"]);
        assert_eq!(actions.statistics(id), ["No storage"]);
        assert_eq!(
            actions.toggle(&shelf, crate::shelf::Flag::Favourite),
            Err("No storage")
        );
        assert_eq!(actions.flags(0), None);
    }

    #[test]
    fn shelf_touches_use_only_visible_actions_and_leave_info_read_only() {
        use sinopia_core::{Frame, touch::Gesture::*};
        let books = Root::new();
        let state = Root::new();
        fs::write(books.0.join("title.epub"), EPUB).unwrap();
        let mut shelf = Shelf::open(&books.0, None).unwrap();
        let mut actions = Actions::new(&state.0);
        let frame = Frame::new(480, 800, 480 * 800).unwrap();
        open_action(&mut actions, &mut shelf, 0);
        let before = state.snapshot();
        // Nine rows at 48 px each, starting at y=208. A tap on Sync
        // info must never activate the highlighted Favourite row.
        for miss in [Hold(240, 224), Tap(240, 207), Tap(1, 224)] {
            assert_eq!(actions.touch(miss, &frame, &mut shelf), Change::None);
        }
        assert_eq!(
            actions.touch(Tap(240, 568), &frame, &mut shelf),
            Change::Redraw
        );
        assert_eq!(
            actions.touch(Tap(240, 400), &frame, &mut shelf),
            Change::None
        );
        assert_eq!(state.snapshot(), before);
        assert_eq!(actions.command(Command::Back, &mut shelf), Change::Closed);
        open_action(&mut actions, &mut shelf, 0);
        assert_eq!(
            actions.touch(Tap(240, 616), &frame, &mut shelf),
            Change::Closed
        );
        assert_eq!(state.snapshot(), before);
    }

    #[test]
    fn only_the_fat_host_uses_backup_progress() {
        let books = Root::new();
        let state = Root::new();
        fs::write(books.0.join("title.epub"), EPUB).unwrap();
        let mut shelf = Shelf::open(&books.0, None).unwrap();
        let id = shelf.selected().unwrap().id.unwrap();
        let path = state.0.join(format!("{id}.position"));
        let mut primary = Actions::new(&state.0);
        let mut fat = Actions::on_fat(&state.0);
        let mut show = |actions: &mut Actions, expected: &[&str]| {
            let before = state.snapshot();
            open_action(actions, &mut shelf, 7);
            assert_eq!(actions.command(Command::Select, &mut shelf), Change::Redraw);
            let Panel::Info("Sync info", rows) = &actions.panel else {
                panic!("missing screen")
            };
            assert_eq!(rows[1], id.to_string());
            assert_eq!(&rows[2..], expected);
            assert_eq!(actions.command(Command::Back, &mut shelf), Change::Closed);
            assert_eq!(state.snapshot(), before);
        };
        fs::write(path.with_extension("bak"), "bad").unwrap();
        show(&mut primary, &["No saved position"]);
        show(&mut fat, &["Damaged save"]);
        fs::write(path.with_extension("bak"), "2:0:13").unwrap();
        fs::write(path.with_extension("new"), "2:1:54").unwrap();
        let recovered = ["Chapter (zero-based)", "0", "Normalized byte", "13"];
        show(&mut primary, &["No saved position"]);
        show(&mut fat, &recovered);
        fs::write(&path, "damaged").unwrap();
        show(&mut primary, &["Damaged save"]);
        show(&mut fat, &recovered);
        fs::write(&path, "2:1:24").unwrap();
        let latest = ["Chapter (zero-based)", "1", "Normalized byte", "24"];
        show(&mut primary, &latest);
        show(&mut fat, &latest);
    }

    #[test]
    fn selected_book_is_snapshotted_once_and_dismissal_keeps_focus_and_state() {
        let books = Root::new();
        let state = Root::new();
        for name in ["bad.epub", "book.epub"] {
            fs::write(books.0.join(name), b"Unreadable").unwrap();
        }
        // Directory order is native. Make its second entry the readable book.
        let second = EpubFiles::open(&books.0).unwrap().nth(1).unwrap().unwrap();
        fs::write(&second, EPUB).unwrap();
        let mut shelf = Shelf::open(&books.0, Some(&second)).unwrap();
        assert_eq!(shelf.focus(), 1);
        let book = shelf.selected().unwrap().id.unwrap();
        let path = state.0.join(format!("{book}.position"));
        fs::write(&path, "2:1:42").unwrap();
        fs::write(state.0.join("recent.ids"), "unrelated").unwrap();
        let mut actions = Actions::new(&state.0);
        actions.refresh(&shelf);
        let original = state.snapshot();
        let mut frame = Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap();
        for key in [Command::Back, Command::Select, Command::Menu] {
            open_action(&mut actions, &mut shelf, 7);
            assert_eq!(actions.command(Command::Select, &mut shelf), Change::Redraw);
            let Panel::Info("Sync info", rows) = &actions.panel else {
                panic!("expected Sync info")
            };
            assert_eq!(*rows, lines(&state.0, book, false));
            actions.draw(&mut frame, SERIF).unwrap();
            let pixels = frame.pixels().to_vec();
            assert_eq!(state.snapshot(), original);
            fs::write(&path, "2:3:99").unwrap();
            frame.clear();
            actions.draw(&mut frame, SERIF).unwrap();
            assert!(frame.pixels() == pixels);
            assert_eq!(actions.command(Command::Down, &mut shelf), Change::None);
            assert_eq!(actions.command(key, &mut shelf), Change::Closed);
            assert_eq!(fs::read(&path).unwrap(), b"2:3:99");
            fs::write(&path, "2:1:42").unwrap();
            assert_eq!(shelf.focus(), 1);
            assert_eq!(shelf.selected().unwrap().id, Some(book));
            assert_eq!(shelf.page_number(), 1);
        }
        open_action(&mut actions, &mut shelf, 8);
        assert_eq!(actions.command(Command::Down, &mut shelf), Change::None);
        assert_eq!(actions.command(Command::Select, &mut shelf), Change::Closed);
        assert!(shelf.focus_row(0));
        open_action(&mut actions, &mut shelf, 7);
        assert_eq!(actions.command(Command::Select, &mut shelf), Change::Redraw);
        assert!(matches!(&actions.panel, Panel::Info(_, rows) if rows == &["No book ID"]));
        assert_eq!(actions.command(Command::Back, &mut shelf), Change::Closed);
        assert_eq!(shelf.focus(), 0);
        assert_eq!(state.snapshot(), original);
    }

    #[test]
    fn sync_info_keeps_every_digit_inside_the_list() {
        let state = Root::new();
        let id = BookId::from_key("dddddddddddddddd").unwrap();
        fs::write(
            state.0.join(format!("{id}.position")),
            format!("2:{}:{}", u32::MAX, u64::MAX),
        )
        .unwrap();
        let info = lines(&state.0, id, false);
        assert_eq!(info[1], "dddddddddddddddd");
        assert_eq!(info[3], u32::MAX.to_string());
        assert_eq!(info[5..].concat(), u64::MAX.to_string());
        let mut actions = Actions::new(&state.0);
        actions.panel = Panel::Info("Sync info", info.clone());
        for (width, height, format) in [
            (480, 800, PixelFormat::Mono1),
            (800, 480, PixelFormat::Mono1),
            (1236, 1648, PixelFormat::Gray8),
            (1264, 1680, PixelFormat::Gray8),
        ] {
            let mut frame = Frame::with_format(width, height, format, usize::MAX).unwrap();
            let n = info.len() + 1;
            let unit = (frame.width().min(frame.height()) / 20).min(frame.height() / (2 * n + 5));
            let top = (frame.height() - (2 * n + 4) * unit) / 2;
            let right = frame.width() / 2 + 6 * unit;
            for font in [SERIF, SANS] {
                actions.draw(&mut frame, font).unwrap();
                for (row, value) in info.iter().enumerate() {
                    let y = top + (3 + 2 * row) * unit;
                    let mut band = y..y + 2 * unit;
                    assert!(
                        band.clone()
                            .any(|y| (right - 12 * unit..right).any(|x| frame.gray_at(x, y) == 0))
                    );
                    assert!(
                        band.all(|y| (right - unit / 4..right).all(|x| frame.gray_at(x, y) == 255)),
                        "clipped {value} at {width}x{height}"
                    );
                }
            }
        }
    }
}
