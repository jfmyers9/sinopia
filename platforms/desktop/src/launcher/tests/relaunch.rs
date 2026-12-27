use super::*;
use crate::launcher::resume::{enabled, last, record, set_enabled};
use sinopia_core::ProgressStore;

fn start(env: &TempEnv) -> Launcher<'_> {
    let mut app = Launcher::with_test_hooks(
        Some(env.state()),
        Some(env.settings()),
        env.opener(),
        || Picked::Cancelled,
        || Picked::Cancelled,
        || Statistics::new(Some(env.stats())),
    );
    app.launch_session();
    app.lifecycle(Cause::Open);
    app
}

#[test]
fn reopening_after_quit_uses_latest_progress_and_back_forgets_only_the_target() {
    for (file, bytes, shelf) in [("standalone.txt", TEXT, false), ("book.epub", EPUB, true)] {
        let env = TempEnv::new();
        let settings_dir = env.settings();
        let settings = Some(settings_dir.as_path());
        let books = env.root.join("Books");
        fs::create_dir(&books).unwrap();
        if shelf {
            state::save_library_dir(&settings_dir, &books).unwrap();
        }
        let path = books.join(file);
        fs::write(&path, bytes).unwrap();
        let mut frame = Frame::new(480, 800, 384_000).unwrap();
        let mut app = start(&env);
        assert_eq!(app.reopen_last(&frame), Change::None);
        assert_eq!(app.open_path(path.clone(), &frame), Change::Redraw);
        let (_, id) = app.current_book().unwrap();
        record(settings, app.current_book()).unwrap();
        assert!(!enabled(settings));
        assert!(last(settings).is_none());
        set_enabled(settings, true).unwrap();
        record(settings, app.current_book()).unwrap();
        assert_eq!(app.command(Command::Right, &frame), Change::Turned);
        app.draw(&mut frame);
        let pixels = frame.pixels().to_vec();
        app.lifecycle(Cause::Close);
        drop(app);
        let store = FileProgressStore::new(env.progress());
        let saved = store.load(id).unwrap().unwrap();
        assert!(saved.byte_offset > 0 || saved.chapter.unwrap_or(0) > 0);

        let mut app = start(&env);
        assert!(app.current_book().is_none());
        assert_eq!(app.reopen_last(&frame), Change::Redraw);
        assert_eq!(app.current_book(), Some((path.as_path(), id)));
        assert_eq!(app.reopen_last(&frame), Change::None);
        frame.clear();
        app.draw(&mut frame);
        assert_eq!(frame.pixels(), pixels.as_slice());
        assert_eq!(app.native_back(&frame), Change::Redraw);
        assert_eq!(app.library_folder(), shelf.then_some(books.as_path()));
        assert!(app.current_book().is_none());
        record(settings, app.current_book()).unwrap();
        assert!(enabled(settings));
        assert_eq!(last(settings), None);
        assert_eq!(start(&env).reopen_last(&frame), Change::None);
        assert_eq!(store.load(id).unwrap(), Some(saved));
    }
}

#[test]
fn explicit_opens_take_precedence_even_if_the_open_fails() {
    let env = TempEnv::new();
    let settings = env.settings();
    let saved = env.root.join("saved.txt");
    let explicit = env.root.join("explicit.epub");
    fs::write(&saved, TEXT).unwrap();
    fs::write(&explicit, EPUB).unwrap();
    let frame = Frame::new(480, 800, 384_000).unwrap();
    set_enabled(Some(&settings), true).unwrap();
    let id = BookId::for_text(std::str::from_utf8(TEXT).unwrap());
    record(Some(&settings), Some((&saved, id))).unwrap();
    let mut app = start(&env);
    assert_eq!(app.open_path(explicit.clone(), &frame), Change::Redraw);
    assert_eq!(app.reopen_last(&frame), Change::None);
    assert_eq!(app.current_book().unwrap().0, explicit);
    assert_eq!(app.native_back(&frame), Change::Redraw);
    assert_eq!(app.reopen_last(&frame), Change::None);
    let mut app = start(&env);
    app.open_path(env.root.join("unknown.txt"), &frame);
    assert_eq!(app.reopen_last(&frame), Change::None);
    assert!(app.current_book().is_none());

    // A direct CLI document is not an ordinary launch, even with a target.
    let (explicit_id, view) = env.opener()(&explicit, &frame, 100, None).unwrap();
    let mut cli = Launcher::single_book(
        view,
        Some(explicit.clone()),
        Some(explicit_id),
        Some(settings.clone()),
        |_, _, _, _| panic!("a CLI book must never open the remembered document"),
    );
    assert_eq!(cli.reopen_last(&frame), Change::None);
    assert_eq!(cli.current_book(), Some((explicit.as_path(), explicit_id)));

    let mut cards = start(&env);
    cards.mode = Mode::Calibration(Card::default());
    assert_eq!(cards.reopen_last(&frame), Change::None);
    assert!(matches!(cards.mode, Mode::Calibration(_)));

    set_enabled(Some(&settings), false).unwrap();
    assert!(!enabled(Some(&settings)));
    assert_eq!(start(&env).reopen_last(&frame), Change::None);
}

#[test]
fn replaced_corrupt_and_missing_books_do_not_start_a_session_or_rewrite_settings() {
    let env = TempEnv::new();
    let settings = env.settings();
    let frame = Frame::new(480, 800, 384_000).unwrap();
    let id = BookId::for_text("an earlier edition");
    set_enabled(Some(&settings), true).unwrap();
    for (file, bytes) in [
        ("text.txt", TEXT),
        ("new.epub", EPUB),
        ("corrupt.epub", TEXT),
    ] {
        let path = env.root.join(file);
        fs::write(&path, bytes).unwrap();
        record(Some(&settings), Some((&path, id))).unwrap();
        let mut app = start(&env);
        assert_eq!(app.reopen_last(&frame), Change::None);
        assert!(app.current_book().is_none());
        fs::remove_file(&path).unwrap();
        assert_eq!(start(&env).reopen_last(&frame), Change::None);
        assert_eq!(last(Some(&settings)), Some((path, id)));
    }
    let large = env.root.join("oversize.txt");
    fs::File::create(&large)
        .unwrap()
        .set_len((16 << 20) + 1)
        .unwrap();
    record(Some(&settings), Some((&large, id))).unwrap();
    let books = env.root.join("Books");
    fs::create_dir(&books).unwrap();
    state::save_library_dir(&settings, &books).unwrap();
    let mut app = start(&env);
    assert_eq!(app.reopen_last(&frame), Change::None);
    assert_eq!(app.library_folder(), Some(books.as_path()));
    assert!(app.current_book().is_none());
    assert!(!env.progress().exists());
    assert!(!env.stats().exists());
    assert!(!env.state().exists());
}
