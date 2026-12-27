use super::*;
use crate::library::tests::EPUB;
use sinopia_core::{Display, Frame, Publication};
use sinopia_esp32::{
    waveshare::Button::Middle,
    x4::{
        Event,
        daily::{Host, Input, Reader},
    },
};
use sinopia_kindle::filesystem::Library;

static RUN: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(true);

struct HostDevice;
impl Host for HostDevice {
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}

#[derive(Default)]
struct Screen(Vec<u8>);
impl Display for Screen {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.0.clear();
        self.0.extend_from_slice(frame.pixels());
        Ok(())
    }
}

struct Fixture {
    desktop: tempfile::TempDir,
    reader: tempfile::TempDir,
    state: PathBuf,
    id: BookId,
    kindle: bool,
}

impl Fixture {
    fn new(kindle: bool) -> Self {
        let desktop = tempfile::tempdir().unwrap();
        let reader = tempfile::tempdir().unwrap();
        let state = reader.path().join(if kindle {
            "extensions/sinopia/state"
        } else {
            "Sinopia"
        });
        fs::create_dir_all(&state).unwrap();
        if kindle {
            fs::create_dir(state.parent().unwrap().join("books")).unwrap();
        }
        fs::write(desktop.path().join("story.epub"), EPUB).unwrap();
        Self {
            desktop,
            reader,
            state,
            id: Publication::open(EPUB).unwrap().book_id(),
            kindle,
        }
    }

    fn plan(&self, import: bool) -> io::Result<Plan> {
        Plan::preview(
            self.desktop.path(),
            &self.state,
            self.kindle,
            import,
            None,
            &RUN,
        )
    }

    fn source(&self) -> PathBuf {
        self.desktop.path().join("story.epub")
    }
    fn target(&self, root: &Path) -> PathBuf {
        root.join(format!("{}.epub", self.id))
    }
}

#[test]
fn review_is_read_only_and_both_directions_keep_epub_bytes_across_renames() {
    for kindle in [true, false] {
        let f = Fixture::new(kindle);
        let send = f.plan(false).unwrap();
        assert_eq!(
            send.counts(),
            Counts {
                added: 1,
                ..Counts::default()
            }
        );
        let dir = send.destination().to_owned();
        if kindle {
            assert_eq!(
                dir,
                f.state
                    .parent()
                    .unwrap()
                    .join("books")
                    .canonicalize()
                    .unwrap()
            )
        } else {
            assert_eq!(dir, f.state.canonicalize().unwrap().join("Books"));
            assert!(!dir.exists());
        }
        let target = f.target(&dir);
        assert!(!target.exists());
        assert_eq!(send.apply(&RUN).unwrap().added, 1);
        assert_eq!(fs::read(&target).unwrap(), EPUB);
        if kindle {
            let library = Library::open_book(&dir, &f.state, &target).unwrap();
            assert_eq!(library.shelf().selected().unwrap().id, Some(f.id));
        } else {
            let mut screen = Screen::default();
            let mut reader = Reader::open(f.reader.path(), &mut HostDevice).unwrap();
            reader.start(&mut screen).unwrap();
            for _ in 0..2 {
                reader
                    .step(
                        &mut screen,
                        Input::Reader(Event::Button(Middle)),
                        &mut HostDevice,
                    )
                    .unwrap();
            }
            assert_eq!(reader.app().session().reader().book_id(), f.id);
        }
        fs::rename(target, dir.join("renamed.EPUB")).unwrap();
        assert_eq!(f.plan(false).unwrap().counts().unchanged, 1);
        fs::remove_file(f.source()).unwrap();
        let get = f.plan(true).unwrap();
        assert_eq!(get.destination(), f.desktop.path().canonicalize().unwrap());
        assert_eq!(get.apply(&RUN).unwrap().added, 1);
        assert_eq!(fs::read(f.target(f.desktop.path())).unwrap(), EPUB);
        assert_eq!(f.plan(true).unwrap().counts().unchanged, 1);
    }
}

// Two synthetic horizontal bands in a 960 × 1600 PNG. The uncompressed
// PNG exceeds the X4 limits on both dimensions and encoded bytes.
const OVERSIZED: &[u8] = include_bytes!("../../../../../tests/fixtures/oversized-cover.epub");

#[test]
fn x4_exchange_prepares_oversized_cover_and_preserves_epub_in_both_directions() {
    use sinopia_device::x4_cover;

    let f = Fixture::new(false);
    fs::write(f.source(), OVERSIZED).unwrap();
    let book = Publication::open(OVERSIZED).unwrap();
    assert_eq!(book.cover_image(x4_cover::MAX_BYTES).unwrap_err(), "limit");
    let id = book.book_id();
    let plan = f.plan(false).unwrap();
    let dir = plan.destination().to_path_buf();
    let cover = dir.join(x4_cover::filename(&book).unwrap());
    assert!(!dir.exists());

    // Rust allocations on the transfer thread. Excludes stack and OS buffers.
    let usage = allocation_counter::measure(|| assert_eq!(plan.apply(&RUN).unwrap().added, 1));
    assert!(usage.bytes_max < 12 << 20, "{usage:?}");
    assert_eq!(fs::read(f.source()).unwrap(), OVERSIZED);
    let target = dir.join(format!("{id}.epub"));
    assert_eq!(fs::read(&target).unwrap(), OVERSIZED);

    let data = fs::read(&cover).unwrap();
    assert!(data.len() <= x4_cover::MAX_BYTES);
    let decoder = png::Decoder::new(io::Cursor::new(data));
    let mut image = decoder.read_info().unwrap();
    let mut gray = vec![0; image.output_buffer_size().unwrap()];
    let info = image.next_frame(&mut gray).unwrap();
    assert_eq!(
        (info.width, info.height, info.color_type),
        (480, 800, png::ColorType::Grayscale)
    );
    assert!(gray[..480 * 400].iter().all(|&v| v == 0));
    assert!(gray[480 * 400..].iter().all(|&v| v == 255));

    // Rename the EPUB and exercise the real Library, Home and sleep paths.
    fs::rename(target, dir.join("renamed.EPUB")).unwrap();
    let mut reader = Reader::open(f.reader.path(), &mut HostDevice).unwrap();
    let mut screen = Screen::default();
    reader.start(&mut screen).unwrap();
    let select = Input::Reader(Event::Button(Middle));
    reader.step(&mut screen, select, &mut HostDevice).unwrap();
    let pixel = |screen: &Screen, x: usize, y: usize| screen.0[y * 60 + x / 8] & (0x80 >> (x % 8));
    assert_eq!(pixel(&screen, 50, 155), 0);
    assert_ne!(pixel(&screen, 50, 215), 0);
    reader.step(&mut screen, select, &mut HostDevice).unwrap();
    let position = reader.app().session().reader().position();
    assert_eq!(reader.app().session().reader().book_id(), id);
    reader
        .step(&mut screen, Input::Home, &mut HostDevice)
        .unwrap();
    assert_eq!(pixel(&screen, 100, 150), 0);
    assert_ne!(pixel(&screen, 100, 340), 0);
    assert_eq!(reader.app().session().reader().position(), position);
    let sleep = reader.into_sleep_screen(&HostDevice);
    assert!(sleep.pixels()[..24_000].iter().all(|&v| v == 0));
    assert!(sleep.pixels()[24_000..].iter().all(|&v| v == 255));

    let mut truncated = fs::read(&cover).unwrap();
    truncated.pop();
    fs::write(&cover, truncated).unwrap();
    let mut reader = Reader::open(f.reader.path(), &mut HostDevice).unwrap();
    reader.start(&mut screen).unwrap();
    assert_ne!(
        reader.into_sleep_screen(&HostDevice).pixels(),
        sleep.pixels()
    );
    assert_eq!(f.plan(false).unwrap().counts().unchanged, 1);
    fs::remove_file(f.source()).unwrap();
    assert_eq!(f.plan(true).unwrap().apply(&RUN).unwrap().added, 1);
    assert_eq!(
        fs::read(f.desktop.path().join(format!("{id}.epub"))).unwrap(),
        OVERSIZED
    );
    assert_eq!(fs::read_dir(f.desktop.path()).unwrap().count(), 1);
}

#[test]
fn x4_fitting_covers_and_kindle_transfers_use_only_the_epub() {
    let platforms = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let fitting = fs::read(platforms.join("esp32/tests/support/cover.epub")).unwrap();
    for (kindle, data) in [(false, fitting.as_slice()), (true, OVERSIZED)] {
        let f = Fixture::new(kindle);
        fs::write(f.source(), data).unwrap();
        let plan = f.plan(false).unwrap();
        let destination = plan.destination().to_path_buf();
        assert_eq!(plan.apply(&RUN).unwrap().added, 1);
        let files = fs::read_dir(destination)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(fs::read(files[0].path()).unwrap(), data);
    }
}

#[test]
fn x4_sees_both_book_folders_while_selected_export_stays_in_library() {
    let f = Fixture::new(false);
    let books = f.reader.path().join("Books");
    fs::create_dir(&books).unwrap();
    fs::write(f.desktop.path().join("invalid.epub"), b"not an epub").unwrap();
    fs::write(f.desktop.path().join(".private.epub"), EPUB).unwrap();
    fs::write(f.desktop.path().join("other.epub"), EPUB).unwrap();
    fs::write(f.desktop.path().join("plain.txt"), b"text").unwrap();
    let plan = f.plan(false).unwrap();
    assert_eq!(
        plan.counts(),
        Counts {
            added: 1,
            rejected: 1,
            unchanged: 1
        }
    );
    assert_eq!(plan.destination(), books.canonicalize().unwrap());
    let selected = |path: &Path, id| {
        Plan::preview(
            f.desktop.path(),
            &f.state,
            false,
            false,
            Some((path, id)),
            &RUN,
        )
    };
    assert_eq!(
        selected(&f.source(), BookId::for_text("wrong"))
            .unwrap()
            .counts()
            .rejected,
        1
    );
    assert!(selected(&books.join("outside.epub"), f.id).is_err());
    let send = selected(&f.source(), f.id).unwrap();
    assert_eq!(
        send.counts(),
        Counts {
            added: 1,
            ..Counts::default()
        }
    );
    let acquired = f.state.join("Books");
    fs::create_dir(&acquired).unwrap();
    fs::write(acquired.join("from-opds.epub"), EPUB).unwrap();
    assert_eq!(selected(&f.source(), f.id).unwrap().counts().unchanged, 1);
    assert_eq!(send.apply(&RUN).unwrap().unchanged, 1);
    assert!(!f.target(&books).exists());
}

#[test]
fn cancellation_stale_source_and_late_destination_never_publish_or_overwrite() {
    let f = Fixture::new(true);
    let send = f.plan(false).unwrap();
    let dir = send.destination().to_owned();
    assert_eq!(
        send.apply(&STOP).unwrap_err().kind(),
        ErrorKind::Interrupted
    );
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    let send = f.plan(false).unwrap();
    fs::write(f.source(), b"changed").unwrap();
    assert_eq!(send.apply(&RUN).unwrap().rejected, 1);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    fs::write(f.source(), EPUB).unwrap();
    let send = f.plan(false).unwrap();
    fs::write(f.target(&dir), b"protected").unwrap();
    assert_eq!(send.apply(&RUN).unwrap().rejected, 1);
    assert_eq!(fs::read(f.target(&dir)).unwrap(), b"protected");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn replaced_media_and_symlinks_are_never_transfer_targets() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new(false);
    let send = f.plan(false).unwrap();
    fs::rename(&f.state, f.reader.path().join("old")).unwrap();
    fs::create_dir(&f.state).unwrap();
    assert!(send.apply(&RUN).is_err());
    assert!(!f.state.join("Books").exists());
    symlink(f.source(), f.desktop.path().join("alias.epub")).unwrap();
    assert_eq!(f.plan(false).unwrap().counts().rejected, 1);
    symlink(f.desktop.path(), f.state.join("Books")).unwrap();
    assert!(f.plan(false).is_err());
    assert!(Plan::preview(f.desktop.path(), f.desktop.path(), true, false, None, &RUN).is_err());
}

#[test]
fn oversized_file_and_exhausted_scan_budget_fail_without_large_allocation() {
    let f = Fixture::new(false);
    File::create(f.source())
        .unwrap()
        .set_len((64 << 20) + 1)
        .unwrap();
    // Heap allocations on this thread only. Excludes the OS page cache,
    // caller stack, other threads and the fixture files above.
    let usage = allocation_counter::measure(|| {
        let plan = f.plan(false).unwrap();
        assert_eq!(plan.counts().rejected, 1);
        assert_eq!(plan.counts().added, 0);
    });
    assert!(usage.bytes_max < 256 * 1024, "{usage:?}");
    let seed = RandomState::new();
    let budget = Budget::new(&RUN, &seed);
    budget.left.set(Some(15));
    fs::write(f.source(), EPUB).unwrap();
    assert_eq!(
        Archive::inspect(&f.source(), true, &budget, None)
            .unwrap_err()
            .kind(),
        ErrorKind::FileTooLarge
    );
}

#[test]
fn a_damaged_late_chapter_fails_even_when_the_spine_identity_matches() {
    let f = Fixture::new(true);
    let mut damaged = EPUB.to_vec();
    let name = b"OPS/text/part 3.xhtml";
    let payload = damaged.windows(name.len()).position(|s| s == name).unwrap() + name.len();
    damaged[payload + 10] ^= 1;
    assert_eq!(Publication::open(&damaged[..]).unwrap().book_id(), f.id);
    fs::write(f.source(), damaged).unwrap();
    let plan = f.plan(false).unwrap();
    assert_eq!(plan.counts().rejected, 1);
    assert_eq!(plan.counts().added, 0);
}

impl Fixture {
    fn preview(
        &self,
        sources: &Sources,
        import: bool,
        selected: Option<&Path>,
    ) -> io::Result<Plan> {
        Plan::preview_sources(
            self.desktop.path(),
            sources,
            &self.state,
            self.kindle,
            import,
            selected.map(|p| (p, self.id)),
            &RUN,
        )
    }
}

#[test]
fn both_readers_use_the_full_shelf_for_selected_bulk_and_receive() {
    for kindle in [false, true] {
        for (watched, recursive) in [(false, true), (true, false), (true, true)] {
            let f = Fixture::new(kindle);
            let extra = tempfile::tempdir().unwrap();
            let root = if watched {
                extra.path()
            } else {
                f.desktop.path()
            };
            let dir = if recursive {
                root.join("Series").join("Volume 1")
            } else {
                root.to_owned()
            };
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join("The Tide Clock.EPUB");
            fs::rename(f.source(), &path).unwrap();
            let sources = Sources {
                recursive,
                folders: if watched {
                    vec![root.to_owned()]
                } else {
                    vec![]
                },
            };
            assert!(f.preview(&Sources::default(), false, Some(&path)).is_err());
            let selected = f.preview(&sources, false, Some(&path)).unwrap();
            let all = f.preview(&sources, false, None).unwrap();
            assert_eq!(selected.counts().added, 1);
            assert_eq!(all.counts(), selected.counts());
            let target = f.target(selected.destination());
            assert_eq!(selected.apply(&RUN).unwrap().added, 1);
            assert_eq!(fs::read(&target).unwrap(), EPUB);
            assert_eq!(all.apply(&RUN).unwrap().unchanged, 1);
            assert_eq!(
                f.preview(&sources, true, None).unwrap().counts().unchanged,
                1
            );

            // A copy arriving in any configured subtree while reviewing
            // an import must preclude a duplicate in the main library.
            fs::remove_file(&path).unwrap();
            let get = f.preview(&sources, true, None).unwrap();
            assert_eq!(get.counts().added, 1);
            assert_eq!(get.destination(), f.desktop.path().canonicalize().unwrap());
            let late = if recursive {
                root.join("Other")
            } else {
                root.to_owned()
            };
            fs::create_dir_all(&late).unwrap();
            let late = late.join("new arrival.epub");
            fs::write(&late, EPUB).unwrap();
            assert_eq!(get.apply(&RUN).unwrap().unchanged, 1);
            assert!(!f.target(f.desktop.path()).exists());
            fs::remove_file(&late).unwrap();
            let incoming = f.preview(&sources, true, None).unwrap();
            assert_eq!(incoming.apply(&RUN).unwrap().added, 1);
            assert_eq!(fs::read(f.target(f.desktop.path())).unwrap(), EPUB);
            assert!(!f.target(extra.path()).exists());
        }
    }
}

#[test]
fn overlapping_roots_do_not_repeat_titles_and_offline_receives_are_blocked() {
    let f = Fixture::new(true);
    let dir = f.desktop.path().join("Series");
    fs::create_dir(&dir).unwrap();
    fs::rename(f.source(), dir.join("Story.epub")).unwrap();
    let mut sources = Sources {
        recursive: true,
        folders: vec![dir.clone()],
    };
    let all = f.preview(&sources, false, None).unwrap();
    assert_eq!(
        all.counts(),
        Counts {
            added: 1,
            ..Default::default()
        }
    );
    assert_eq!(all.apply(&RUN).unwrap().added, 1);
    sources.folders.push(dir.join("Missing"));
    let all = f.preview(&sources, false, None).unwrap();
    assert_eq!(all.counts().unchanged, 1);
    assert_eq!(all.unavailable_sources(), 1);
    assert_eq!(
        f.preview(&sources, true, None).err().unwrap().kind(),
        ErrorKind::NotConnected
    );
    for watched in [
        f.reader.path().to_owned(),
        f.state.clone(),
        all.destination().to_owned(),
    ] {
        sources.folders = vec![watched];
        assert!(f.preview(&sources, false, None).is_err());
        assert!(f.preview(&sources, true, None).is_err());
    }
}

#[cfg(unix)]
#[test]
fn nested_selection_rejects_escape_hidden_paths_symlinks_and_replaced_parent() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new(true);
    let root = f.desktop.path();
    let dir = root.join("Series");
    fs::create_dir(&dir).unwrap();
    let hidden = root.join(".private");
    fs::create_dir(&hidden).unwrap();
    fs::write(hidden.join("ignored.epub"), EPUB).unwrap();
    let nested = dir.join("story.epub");
    fs::rename(f.source(), &nested).unwrap();
    symlink(&dir, root.join("alias")).unwrap();
    let sources = Sources {
        recursive: true,
        folders: Vec::new(),
    };
    for path in [
        root.join("alias/story.epub"),
        root.join("Series/../Series/story.epub"),
        hidden.join("ignored.epub"),
    ] {
        assert!(f.preview(&sources, false, Some(&path)).is_err());
    }
    let plan = f.preview(&sources, false, None).unwrap();
    assert_eq!(
        plan.counts(),
        Counts {
            added: 1,
            ..Default::default()
        }
    );
    let target = f.target(plan.destination());
    let selected = f.preview(&sources, false, Some(&nested)).unwrap();
    fs::rename(&dir, root.join("moved")).unwrap();
    fs::create_dir(&dir).unwrap();
    fs::write(nested, EPUB).unwrap();
    assert!(selected.apply(&RUN).is_err());
    assert!(plan.apply(&RUN).is_err());
    assert!(!target.exists());
}

#[test]
fn recursive_scan_checks_cancellation_between_entries_and_caps_discovered_books() {
    let f = Fixture::new(false);
    let stop = AtomicBool::new(false);
    let seed = RandomState::new();
    let budget = Budget::new(&stop, &seed);
    let sources = Sources {
        recursive: true,
        folders: Vec::new(),
    };
    let (scope, _) = Scope::desktop(f.desktop.path(), &sources, false, &budget).unwrap();
    assert_eq!(
        scope
            .scan(&budget, |_, _| stop.store(true, Ordering::Relaxed))
            .unwrap_err()
            .kind(),
        ErrorKind::Interrupted
    );
    stop.store(false, Ordering::Relaxed);
    let nested = f.desktop.path().join("many");
    fs::create_dir(&nested).unwrap();
    for index in 0..MAX_BOOKS {
        fs::write(nested.join(format!("{index}.epub")), []).unwrap();
    }
    // Measure enumeration only. Excludes fixture construction, OS file
    // caches, caller stack and the independent EPUB decoder budget.
    let usage = allocation_counter::measure(|| {
        assert_eq!(
            scope.scan(&budget, |_, _| {}).unwrap_err().kind(),
            ErrorKind::FileTooLarge
        );
    });
    assert!(usage.bytes_max < 128 * 1024, "{usage:?}");
}
