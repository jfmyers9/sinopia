use sinopia_core::Frame;
use sinopia_esp32::sdcard::Session;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

pub(super) const EPUB: &[u8] = include_bytes!("../../../../examples/the-tide-clock.epub");

pub(super) struct Card(pub(super) PathBuf);

impl Card {
    pub(super) fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "sinopia-card-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    pub(super) fn open(&self, frame: &Frame) -> Session<'_> {
        Session::open(Some(&self.0), frame, |_| {}).unwrap()
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

/// Create a distinct book identity with the same chapter layout.
pub(super) fn another_epub(source: &Path, destination: &Path) {
    rewrite_epub(source, destination, "The Tide Clock", "Another Tide Clock");
}

pub(super) fn rewrite_epub(source: &Path, destination: &Path, old: &str, new: &str) {
    let status = Command::new("python3")
        .args([
            "-c",
            r#"
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as src, zipfile.ZipFile(sys.argv[2], "w") as out:
    for entry in src.infolist():
        data = src.read(entry)
        out.writestr(entry, data.replace(sys.argv[3].encode(), sys.argv[4].encode()))
"#,
        ])
        .args([source, destination])
        .args([old, new])
        .status()
        .unwrap();
    assert!(status.success());
}
