//! Peak live Rust allocations on the calling thread. Static font data,
//! fixture generation, filesystem cache pages and stack space are excluded.
use sinopia_core::{
    EpubError, EpubLimits, Frame, Input, PixelFormat, Publication, TextReader, TextStyle, View,
};
use sinopia_storage::{FileCache, FileReader, library::EpubShelf};
use std::{
    fs::{self, File},
    path::Path,
    process::Command,
    rc::Rc,
};

const FONT: &[u8] = include_bytes!("../assets/fonts/LiberationSerif-Regular.ttf");

fn peak(name: &str, limit_kib: u64, run: impl FnOnce()) -> u64 {
    let bytes = allocation_counter::measure(run).bytes_max;
    println!(
        "{name:<35} {:>7.1} KiB   limit {limit_kib} KiB",
        bytes as f64 / 1024.0
    );
    assert!(bytes <= limit_kib * 1024, "{name} exceeded its heap budget");
    bytes
}

fn open(dir: &Path, name: &str) -> Result<Publication<'static>, EpubError> {
    let file = File::open(dir.join(format!("{name}.epub"))).unwrap();
    Publication::with_limits(FileReader::from(file), EpubLimits::embedded())
}

fn frame(format: PixelFormat) -> Frame {
    let bytes = match format {
        PixelFormat::Gray8 => 384_000,
        PixelFormat::Mono1 => 48_000,
    };
    Frame::with_format(480, 800, format, bytes).unwrap()
}

fn exercise(dir: &Path, name: &str, format: PixelFormat, frame_kib: u64) -> u64 {
    let cache = dir.join(format!("{name}-{format:?}"));
    let mut saved = None;
    let cold = peak(
        &format!("{name}: cold pagination + render"),
        frame_kib + 137,
        || {
            let mut frame = frame(format);
            let book = open(dir, name)
                .unwrap()
                .with_cache(FileCache::open(&cache).unwrap());
            let mut reader =
                TextReader::from_publication(Rc::new(book), 0, FONT, &frame, TextStyle::new(24))
                    .unwrap();
            reader.render(&mut frame);
            let pages = reader.try_index_more(usize::MAX).unwrap().unwrap();
            assert!(reader.try_go_to_page(pages - 1).unwrap());
            reader.render(&mut frame);
            saved = Some(reader.position());
            assert!(reader.try_go_to_page(2).unwrap());
            reader.render(&mut frame);
            std::hint::black_box(frame.pixels());
        },
    );
    // Isolate resume from the one-time cost of package discovery.
    let book = open(dir, name)
        .unwrap()
        .with_cache(FileCache::open(&cache).unwrap());
    let saved = saved.unwrap();
    peak(
        &format!("{name}: warm resume + previous"),
        frame_kib + 73,
        || {
            let mut frame = frame(format);
            let mut reader =
                TextReader::from_publication(Rc::new(book), 0, FONT, &frame, TextStyle::new(24))
                    .unwrap();
            assert!(reader.try_restore_position(saved).unwrap());
            assert_eq!(reader.position(), saved);
            assert!(reader.try_turn(Input::Previous).unwrap());
            reader.render(&mut frame);
            std::hint::black_box(frame.pixels());
        },
    );
    cold
}

// Isolate footer discovery from the inflater and XML parser. The entry
// count guard fires immediately after the archive opens.
fn check_zip_stack() {
    std::thread::Builder::new()
        .stack_size(48 * 1024)
        .spawn(|| {
            let sample = include_bytes!("../tests/fixtures/the-tide-clock.epub");
            let limits = EpubLimits {
                archive_entries: 0,
                ..EpubLimits::embedded()
            };
            assert!(matches!(
                Publication::with_limits(&sample[..], limits),
                Err(EpubError::Limit)
            ));
        })
        .unwrap()
        .join()
        .unwrap();
}

// Measure the browser separately from the active reader and display.
fn browse(dir: &Path, count: usize) -> u64 {
    let directory = dir.join(format!("shelf-{count}"));
    peak(&format!("{count} EPUBs: five-file window"), 128, || {
        let mut shelf = EpubShelf::<5>::open(&directory, None).unwrap();
        let mut seen = 0;
        loop {
            assert!(shelf.selected().unwrap().id.is_some());
            seen += 1;
            if !shelf.step(Input::Next).unwrap() {
                break;
            }
        }
        assert_eq!(seen, count);
        for _ in 0..5 {
            assert!(shelf.step(Input::Previous).unwrap());
        }
        assert_eq!(shelf.page_number(), count / 5 - 1);
    })
}

fn main() {
    check_zip_stack();
    let dir = std::env::temp_dir().join(format!("sinopia-memory-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    assert!(
        Command::new("python3")
            .args(["-c", include_str!("fixtures.py")])
            .current_dir(&dir)
            .status()
            .unwrap()
            .success()
    );

    println!("Peak live Rust heap, embedded limits, 480 × 800");
    for (name, fixture) in [
        ("240 KiB deflated package", "padded"),
        ("240 KiB stored package", "stored"),
    ] {
        peak(name, 96, || {
            assert_eq!(open(&dir, fixture).unwrap().spine().len(), 1);
        });
    }
    peak("7 MiB package rejected", 80, || {
        assert!(matches!(open(&dir, "oversized"), Err(EpubError::Limit)));
    });
    peak("7 MiB package, default limits", 96, || {
        let file = File::open(dir.join("oversized.epub")).unwrap();
        assert_eq!(
            Publication::open(FileReader::from(file))
                .unwrap()
                .spine()
                .len(),
            1
        );
    });
    peak("2,000 additional entries", 512, || {
        assert_eq!(open(&dir, "manifest").unwrap().spine().len(), 1);
    });
    let small = browse(&dir, 10);
    let large = browse(&dir, 1000);
    assert!(large <= small + 4096, "heap grew with the book count");
    for (format, frame_kib) in [(PixelFormat::Gray8, 375), (PixelFormat::Mono1, 47)] {
        println!("{format:?}");
        let short = exercise(&dir, "short", format, frame_kib);
        let long = exercise(&dir, "long", format, frame_kib);
        assert!(
            long <= short + 24 * 1024,
            "heap growth from 64 KiB to 4 MiB chapter"
        );
        peak(
            "128 chapters: reverse across spine",
            frame_kib + 201,
            || {
                let mut frame = frame(format);
                let book = open(&dir, "many")
                    .unwrap()
                    .with_cache(FileCache::open(dir.join(format!("many-{format:?}"))).unwrap());
                let mut reader = TextReader::from_publication(
                    Rc::new(book),
                    1,
                    FONT,
                    &frame,
                    TextStyle::new(24),
                )
                .unwrap();
                assert!(reader.try_turn(Input::Previous).unwrap());
                assert_eq!(reader.chapter_index(), Some(0));
                reader.render(&mut frame);
                std::hint::black_box(frame.pixels());
            },
        );
    }
    fs::remove_dir_all(dir).unwrap();
}
