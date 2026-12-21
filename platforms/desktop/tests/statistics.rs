use std::{env, process::Command, time::SystemTime};

#[test]
fn exporting_books_or_cards_creates_no_reading_history() {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "sinopia-export-stats-{}-{stamp}",
        std::process::id()
    ));
    for args in [
        &["tests/fixtures/the-tide-clock.txt"][..],
        &["tests/fixtures/the-tide-clock.epub", "--page", "2"],
        &["--card", "cover"],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_sinopia"))
            .env("SINOPIA_STATISTICS_DIR", &dir)
            .args(args)
            .args(["--output", "-"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(result.stdout.starts_with(b"P5\n"));
        assert!(!dir.exists());
    }
}
