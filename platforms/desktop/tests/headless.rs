use std::process::{Command, Output};

fn export(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sinopia"))
        .args(args)
        .args(["--output", "-"])
        .output()
        .unwrap()
}

// FNV-1a of the complete PGM, including the header. Review visual changes
// before updating these values. No platform-specific image encoder is used.
fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c9dc5, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x01000193)
    })
}

#[test]
fn reference_images() {
    for (profile, w, h, cover, resolution) in [
        ("x4-pro", 480, 800, 0x974abf27, 0xdc7895b2),
        ("waveshare", 800, 480, 0x5e20abe7, 0x1d7600da),
        ("pw5", 1236, 1648, 0x440267d0, 0x8826f58a),
        ("pw6", 1264, 1680, 0xdb18ba3f, 0x938d4e94),
    ] {
        for (card, expected) in [("cover", cover), ("resolution", resolution)] {
            let result = export(&["--profile", profile, "--card", card]);
            assert!(result.status.success(), "{result:?}");
            let header = format!("P5\n{w} {h}\n255\n");
            assert!(result.stdout.starts_with(header.as_bytes()));
            assert_eq!(result.stdout.len(), header.len() + w * h);
            assert_eq!(checksum(&result.stdout), expected, "{profile} {card}");
        }
    }
}

#[test]
fn default_profile_respects_exact_frame_limit() {
    let result = export(&["--frame-budget", "383999"]);
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("384000 bytes"));
    let result = export(&["--frame-budget", "384000"]);
    assert!(result.status.success());
    assert_eq!(checksum(&result.stdout), 0x974abf27);
}

const SAMPLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/the-tide-clock.txt"
);
const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/sinopia-fonts/fonts/LiberationSerif-Regular.ttf"
);

#[test]
fn named_faces_match_explicit_font_files_in_both_orientations() {
    let sans = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/sinopia-fonts/fonts/LiberationSans-Regular.ttf"
    );
    let epub = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/the-tide-clock.epub"
    );
    for (profile, source) in [("x4-pro", SAMPLE), ("waveshare", epub)] {
        let render = |options: &[&str]| {
            let args = [
                source,
                "--profile",
                profile,
                "--margin",
                "22",
                "--line-gap",
                "9",
                "--pixel-format",
                "mono1",
                "--frame-budget",
                "48000",
            ];
            let result = export(&[&args[..], options].concat());
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            result.stdout
        };
        let original = render(&[]);
        let alternate = render(&["--typeface", "sans"]);
        assert!(original == render(&["--typeface", "serif"]));
        assert!(alternate == render(&["--font", sans]));
        assert!(original != alternate);
    }
    for args in [
        &[SAMPLE, "--typeface", "unknown"][..],
        &[SAMPLE, "--font", FONT, "--typeface", "sans"],
        &[SAMPLE, "--typeface", "serif", "--font", FONT],
        &["--typeface", "sans"],
    ] {
        let result = export(args);
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
    }
}

#[test]
fn packed_frames_export_binary_pixels_with_a_48k_budget() {
    let failed = export(&["--frame-budget", "47999", "--pixel-format", "mono1"]);
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("48000 bytes"));
    for source in [
        &[SAMPLE][..],
        &["--card", "resolution"],
        &[
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/the-tide-clock.epub"
            ),
            "--page",
            "2",
        ],
    ] {
        let options = [
            "--pixel-format",
            "mono1",
            "--frame-budget",
            "48000",
            "--embedded-limits",
        ];
        let result = export(&[&options[..], source].concat());
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let pixels = result.stdout.strip_prefix(b"P5\n480 800\n255\n").unwrap();
        assert_eq!(pixels.len(), 384_000);
        assert!(pixels.contains(&0) && pixels.contains(&255));
        assert!(pixels.iter().all(|&v| v == 0 || v == 255));
    }
}

#[test]
fn text_export_uses_the_requested_page_font_and_size() {
    let first = export(&[SAMPLE]);
    let book_settings = export(&["--book-settings", SAMPLE]);
    assert!(book_settings.status.success());
    assert!(first.stdout == book_settings.stdout);
    let explicit = export(&["--text", SAMPLE, "--font", FONT, "--page", "1"]);
    let next = export(&[SAMPLE, "--page", "2"]);
    let larger = export(&[SAMPLE, "--font-size", "28"]);
    for result in [&first, &explicit, &next, &larger] {
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let pixels = result.stdout.strip_prefix(b"P5\n480 800\n255\n").unwrap();
        assert_eq!(pixels.len(), 384_000);
        assert!(pixels.contains(&0));
        assert!(pixels.iter().any(|&p| p > 0 && p < 255));
    }
    assert!(first.stdout == explicit.stdout);
    assert!(first.stdout != next.stdout);
    assert!(first.stdout != larger.stdout);
}

#[test]
fn invalid_reader_options_fail_before_export() {
    for args in [
        &[SAMPLE, "--page", "0"][..],
        &["--pixel-format", "unknown"],
        &[SAMPLE, "--page", "999"],
        &[SAMPLE, "--font-size", "0"],
        &[SAMPLE, "--font", SAMPLE],
        &[SAMPLE, "--card", "cover"],
        &["--page", "2"],
        &["--book-settings"],
        &[FONT], // binary data is not UTF-8
    ] {
        let result = export(args);
        assert!(!result.status.success(), "{args:?}");
        assert!(result.stdout.is_empty());
        assert!(result.stderr.starts_with(b"sinopia: "));
    }
}

#[test]
fn epub_positional_input_and_chapter_export() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/the-tide-clock.epub"
    );
    let first = export(&[path]);
    let chapter = export(&["--epub", path, "--chapter", "2"]);
    let second = export(&[path, "--page", "2"]);
    for page in [&first, &chapter, &second] {
        assert!(
            page.status.success(),
            "{}",
            String::from_utf8_lossy(&page.stderr)
        );
        assert!(page.stdout.starts_with(b"P5\n480 800\n255\n"));
    }
    assert!(first.stdout != chapter.stdout);
    assert!(chapter.stdout == second.stdout);
    let embedded = export(&[path, "--embedded-limits", "--chapter", "2"]);
    assert!(embedded.status.success());
    assert!(embedded.stdout == chapter.stdout);
    for options in [
        ["--chapter-limit", "900", "--embedded-limits"],
        ["--embedded-limits", "--chapter-limit", "900"],
    ] {
        let failed = export(&[&[path, "--chapter", "2"][..], &options].concat());
        assert!(!failed.status.success());
        assert!(String::from_utf8_lossy(&failed.stderr).contains("limits"));
    }
    for args in [
        &["--epub", SAMPLE][..],
        &[path, "--chapter", "0"],
        &[path, "--chapter", "4"],
        &[path, "--chapter", "1", "--page", "1"],
        &[SAMPLE, "--chapter", "1"],
    ] {
        let invalid = export(args);
        assert!(!invalid.status.success());
        assert!(invalid.stdout.is_empty());
    }
}

#[test]
fn exports_leave_local_progress_untouched() {
    use sinopia_core::{Frame, Input, ProgressStore, TextReader, TextStyle, View};
    use sinopia_storage::FileProgressStore;
    use std::{env, fs, time::SystemTime};

    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().join(format!("sinopia-export-{}-{stamp}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut store = FileProgressStore::new(&dir);
    let frame = Frame::new(480, 800, 384000).unwrap();
    let font = fs::read(FONT).unwrap();
    let mut reader = TextReader::new(
        fs::read_to_string(SAMPLE).unwrap(),
        &font,
        &frame,
        TextStyle::new(24),
    )
    .unwrap();
    reader.handle(Input::Next);
    store.save(reader.book_id(), reader.position()).unwrap();
    for args in [&[][..], &["--page", "1"]] {
        let result = Command::new(env!("CARGO_BIN_EXE_sinopia"))
            .env("SINOPIA_PROGRESS_DIR", &dir)
            .arg(SAMPLE)
            .args(args)
            .args(["--output", "-"])
            .output()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(result.stdout, export(&[SAMPLE, "--page", "1"]).stdout);
        assert_eq!(
            store.load(reader.book_id()).unwrap(),
            Some(reader.position())
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn chapter_limit_is_enforced_only_for_requested_chapters() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/the-tide-clock.epub"
    );
    let first = export(&[path, "--chapter-limit", "900"]);
    assert!(first.status.success());
    let too_large = export(&[path, "--chapter-limit", "900", "--page", "2"]);
    assert!(!too_large.status.success());
    assert!(String::from_utf8_lossy(&too_large.stderr).contains("limits"));
    let third = export(&[path, "--chapter-limit", "900", "--chapter", "3"]);
    assert!(third.status.success());
    assert!(third.stdout == export(&[path, "--page", "4"]).stdout);
}

#[test]
fn typography_exports_ignore_saved_settings_and_only_use_explicit_options() {
    use std::{env, fs, time::SystemTime};
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "sinopia-type-export-{}-{stamp}",
        std::process::id()
    ));
    fs::create_dir(&dir).unwrap();
    let record = format!("37 4 22\n{FONT}");
    fs::write(dir.join("typography-v1"), &record).unwrap();
    let run = |args: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_sinopia"))
            .env("SINOPIA_SETTINGS_DIR", &dir)
            .arg(SAMPLE)
            .args(args)
            .args(["--output", "-"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    };
    let original = run(&[]);
    assert!(
        original
            == run(&[
                "--font",
                FONT,
                "--font-size",
                "24",
                "--margin",
                "30",
                "--line-gap",
                "6"
            ])
    );
    assert!(original != run(&["--margin", "0"]));
    assert!(original != run(&["--line-gap", "0"]));
    assert!(original != run(&["--font-size", "32"]));
    assert!(!export(&[SAMPLE, "--margin", "9999"]).status.success());
    assert!(!export(&["--line-gap", "8"]).status.success());
    assert_eq!(
        fs::read_to_string(dir.join("typography-v1")).unwrap(),
        record
    );
    fs::remove_dir_all(dir).unwrap();
}
