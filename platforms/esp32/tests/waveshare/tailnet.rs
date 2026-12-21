use super::{Card, Change, DOWN, EPUB, HoldMiddle, Simulator, UP, checksum};
use sinopia_core::ProgressStore;
use sinopia_storage::FileProgressStore;
use std::{
    env,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

fn copy_to_card(source: &Path, destination: &Path, limit: usize) {
    let mut input = File::open(source).unwrap().take(limit as u64);
    let mut output = File::create(destination).unwrap();
    io::copy(&mut input, &mut output).unwrap();
    output.sync_all().unwrap();
}

fn check_directory(dir: &Path, expected: &[&str]) {
    assert_eq!(fs::read_dir(dir).unwrap().count(), expected.len());
    for name in expected {
        let path = dir.join(name);
        let kind = path.symlink_metadata().unwrap().file_type();
        if kind.is_file() {
            let data = fs::read(path).unwrap();
            assert!(!data.windows(HOST_ONLY.len()).any(|part| part == HOST_ONLY));
        } else {
            assert!(kind.is_dir());
        }
    }
}

// The Python wrapper supplies this marker instead of real host settings.
const HOST_ONLY: &[u8] = b"sinopia-host-only-fixture";

#[test]
fn staged_tide_clock() {
    let card = Card::new();
    let books = card.0.join("Books");
    fs::create_dir(&books).unwrap();
    let partial = books.join("0001.epub.part");
    let book = books.join("0001.epub");
    let state = card.0.join("Sinopia");
    let external = env::var_os("SINOPIA_STAGED_EPUB");
    {
        // Ordinary cargo tests use a file on disk too. The verifier requires
        // an external input and never retries a failed copy with the sample.
        let source = external.as_ref().map(PathBuf::from).unwrap_or_else(|| {
            // Only the built-in fixture may be a Bazel runfiles link.
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/the-tide-clock.epub")
                .canonicalize()
                .unwrap()
        });
        assert!(source.symlink_metadata().unwrap().is_file());
        copy_to_card(&source, &partial, EPUB.len() / 2);
        let mut interrupted = Simulator::boot(&card);
        assert!(interrupted.session.path().is_none());
        assert_eq!(interrupted.press(HoldMiddle), Change::Opened);
        assert!(interrupted.session.shelf().unwrap().books().is_empty());
        drop(interrupted);
        assert!(!state.exists());

        // Retry the transfer with the reader off. The compiled-in fixture is
        // only the expected result, never the source of the bytes on the SD.
        copy_to_card(&source, &partial, EPUB.len() + 1);
        assert!(
            fs::read(&partial).unwrap() == EPUB,
            "Expected the unmodified Tide Clock EPUB"
        );
        fs::rename(&partial, &book).unwrap();
    }

    // No staging file or network handle is available to either reader.
    let mut sim = Simulator::boot(&card);
    assert_eq!(sim.session.path(), Some(book.as_path()));
    assert!(
        sim.session
            .reader()
            .page_text()
            .contains("The Harbour Bell")
    );
    let id = sim.session.reader().book_id();
    let opening = checksum(&sim.frame);
    assert_eq!(sim.press(DOWN), Change::Turned);
    assert_ne!(checksum(&sim.frame), opening);
    assert_eq!(sim.press(UP), Change::Turned);
    assert_eq!(checksum(&sim.frame), opening);
    for _ in 0..3 {
        assert_eq!(sim.press(DOWN), Change::Turned);
    }
    let anchor = sim.session.screen().anchor();
    assert_eq!(anchor.chapter, Some(1));
    assert!(anchor.byte_offset > 0);
    let page = checksum(&sim.frame);
    drop(sim);

    let progress = FileProgressStore::on_fat(&state);
    assert_eq!(progress.load(id).unwrap(), Some(anchor));
    let mut resumed = Simulator::boot(&card);
    assert_eq!(resumed.session.path(), Some(book.as_path()));
    assert_eq!(resumed.session.reader().book_id(), id);
    assert_eq!(resumed.session.screen().anchor(), anchor);
    assert_eq!(checksum(&resumed.frame), page);
    assert_eq!(resumed.session.tools().totals().turns, 5);
    assert_eq!(resumed.press(DOWN), Change::Turned);
    let next = resumed.session.screen().anchor();
    assert_ne!(next, anchor);
    assert_eq!(progress.load(id).unwrap(), Some(next));
    drop(resumed);

    check_directory(&card.0, &["Books", "Sinopia"]);
    check_directory(&books, &["0001.epub"]);
    assert!(fs::read(book).unwrap() == EPUB);
    check_directory(
        &state,
        &[
            "last.id",
            "last.txt",
            "statistics",
            &format!("{id}.position"),
            &format!("{id}.bak"),
        ],
    );
    check_directory(
        &state.join("statistics"),
        &[&format!("{id}.txt"), &format!("{id}.bak")],
    );
    if external.is_some() {
        println!("Verified external Waveshare EPUB");
    }
}
