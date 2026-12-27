use super::*;
use std::os::unix::fs::symlink;

static RUN: AtomicBool = AtomicBool::new(false);
const NOTE: &str = "state/progress/notebook-v1/0123456789abcdef.notes";
const MARK: &str = "state/progress/annotations/0123456789abcdef.marks";
const POSITION: &str = "state/progress/0123456789abcdef.position";
const LAYOUT: &str = "settings/layout-v1";
const FILES: [&str; 8] = [
    NOTE,
    MARK,
    POSITION,
    LAYOUT,
    "state/library-favourites-v1",
    "state/library-continue-v1",
    "state/statistics/0123456789abcdef/1.session",
    "state/recovery-v1/0123456789abcdef/0123456789abcdef.pending",
];

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}
fn flat(path: PathBuf) -> Roots {
    Roots::new(path.clone(), path)
}
fn sample(dir: &Path) -> (Roots, PathBuf) {
    let src = flat(dir.join("source"));
    let backup = dir.join("profile.sinopia-backup");
    for name in FILES {
        write(&src.path(name).unwrap(), name.as_bytes());
    }
    (src, backup)
}

#[test]
fn round_trip_merges_logical_roots_without_copying_credentials_or_following_links() {
    let t = tempfile::tempdir().unwrap();
    let (source, archive) = sample(t.path());
    for p in [
        "koreader-sync.conf",
        "opds.url",
        "progress/9876543210abcdef.kosync",
        "books/unrelated.epub",
    ] {
        write(&source.settings.join(p), b"test-secret");
    }
    symlink(
        source.settings.join("opds.url"),
        source.settings.join("appearance-v1"),
    )
    .unwrap();
    fs::hard_link(
        source.settings.join("opds.url"),
        source.settings.join("library-v1"),
    )
    .unwrap();
    let summary = create(&source, &archive, &RUN).unwrap();
    assert_eq!(
        (
            summary.files,
            summary.excluded,
            summary.unsafe_paths,
            summary.skipped
        ),
        (FILES.len(), 3, 3, 6)
    );
    assert!(
        !fs::read(&archive)
            .unwrap()
            .windows(11)
            .any(|w| w == b"test-secret")
    );
    assert_eq!(
        create(&source, &archive, &RUN).unwrap_err().kind(),
        AlreadyExists
    );
    let mut split = Roots::new(t.path().join("config"), t.path().join("state"));
    split.progress = split.state.clone();
    split.statistics = Some(t.path().join("stats"));
    split.recovery = t.path().join("journal");
    let plan: Plan = preview(&split, &archive, &RUN).unwrap();
    assert_eq!(plan.summary, summary);
    assert!(!split.state.exists());
    assert_eq!(plan.apply(&RUN).unwrap(), summary);
    for name in FILES {
        assert_eq!(
            fs::read(split.path(name).unwrap()).unwrap(),
            name.as_bytes()
        );
    }
    let again = preview(&split, &archive, &RUN).unwrap();
    assert_eq!(again.summary.identical, FILES.len());
    assert_eq!(again.summary.conflicts, 0);
    again.apply(&RUN).unwrap();
    let other = t.path().join("again");
    create(&split, &other, &RUN).unwrap();
    let back = flat(t.path().join("combined"));
    preview(&back, &other, &RUN).unwrap().apply(&RUN).unwrap();
    for name in FILES {
        assert_eq!(fs::read(back.path(name).unwrap()).unwrap(), name.as_bytes());
    }
}

#[test]
fn late_changes_extra_notebook_records_and_missing_statistics_block_merge() {
    let t = tempfile::tempdir().unwrap();
    let (src, archive) = sample(t.path());
    create(&src, &archive, &RUN).unwrap();
    let mut dst = flat(t.path().join("destination"));
    dst.statistics = None;
    assert_eq!(preview(&dst, &archive, &RUN).unwrap().summary.conflicts, 1);
    dst.statistics = Some(dst.state.join("statistics"));
    let stale = preview(&dst, &archive, &RUN).unwrap();
    let newer = dst.path(MARK).unwrap();
    let pending = dst.path(NOTE).unwrap().with_extension("pending");
    write(&newer, b"newer");
    write(&pending, b"pending");
    assert!(stale.apply(&RUN).is_err());
    let plan = preview(&dst, &archive, &RUN).unwrap();
    assert_eq!(plan.summary.conflicts, 2);
    assert!(plan.apply(&RUN).is_err());
    assert_eq!(fs::read(newer).unwrap(), b"newer");
    assert_eq!(fs::read(pending).unwrap(), b"pending");
    assert!(!dst.path(NOTE).unwrap().exists());
    assert!(!dst.path(LAYOUT).unwrap().exists());
}

#[test]
fn invalid_crc_trailing_data_substituted_archive_and_cancellation_leave_no_records() {
    let t = tempfile::tempdir().unwrap();
    let (src, archive) = sample(t.path());
    create(&src, &archive, &RUN).unwrap();
    let dst = flat(t.path().join("destination"));
    let bytes = fs::read(&archive).unwrap();
    let reviewed = preview(&dst, &archive, &RUN).unwrap();
    let other = t.path().join("different");
    write(&src.path(NOTE).unwrap(), b"replacement");
    create(&src, &other, &RUN).unwrap();
    fs::rename(other, &archive).unwrap();
    assert!(reviewed.apply(&RUN).is_err());
    assert!(!dst.path(MARK).unwrap().exists());
    let cancel = AtomicBool::new(true);
    assert!(
        preview(&dst, &archive, &RUN)
            .unwrap()
            .apply(&cancel)
            .is_err()
    );
    assert!(!dst.path(POSITION).unwrap().exists());
    assert_eq!(
        create(&src, &t.path().join("cancelled"), &cancel)
            .unwrap_err()
            .kind(),
        Interrupted
    );
    let mut damaged = bytes.clone();
    let n = damaged.len();
    damaged[n - 5] ^= 1;
    for blob in [
        damaged,
        bytes[..n - 2].to_vec(),
        [&bytes[..], b"X"].concat(),
    ] {
        write(&archive, &blob);
        assert!(preview(&dst, &archive, &RUN).is_err());
    }
}

fn raw(names: &[&str]) -> Vec<u8> {
    let mut data = b"Sinopia profile\0\x01".to_vec();
    data.extend((names.len() as u32).to_le_bytes());
    data.extend([0; 8]);
    for name in names {
        data.extend((name.len() as u16).to_le_bytes());
        data.extend(name.as_bytes());
        data.extend(0u64.to_le_bytes());
    }
    data.extend(crc32fast::hash(&data).to_le_bytes());
    data
}

#[test]
fn checked_paths_and_order_even_for_well_checksummed_input() {
    let t = tempfile::tempdir().unwrap();
    let archive = t.path().join("test");
    let dst = flat(t.path().join("target"));
    for names in [
        &["settings/../../overwritten"][..],
        &["/settings/layout-v1"],
        &["settings//layout-v1"],
        &["settings/koreader-sync.conf"],
        &[NOTE, NOTE],
        &[MARK, LAYOUT],
    ] {
        write(&archive, &raw(names));
        assert!(preview(&dst, &archive, &RUN).is_err());
    }
    assert!(!dst.state.exists());
    write(&archive, &raw(&[NOTE]));
    let plan = preview(&dst, &archive, &RUN).unwrap();
    let path = dst.path(NOTE).unwrap();
    let outside = t.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::create_dir_all(&dst.progress).unwrap();
    symlink(&outside, path.parent().unwrap()).unwrap();
    assert!(plan.apply(&RUN).is_err());
    assert!(preview(&dst, &archive, &RUN).is_err());
    assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
}

#[test]
fn file_limits_and_chunked_copy_bound_heap() {
    let t = tempfile::tempdir().unwrap();
    let src = flat(t.path().join("source"));
    let dst = flat(t.path().join("target"));
    let archive = t.path().join("test");
    let path = src.path(NOTE).unwrap();
    write(&path, b"");
    let resize = |n| {
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(n)
            .unwrap()
    };
    resize(MAX_FILE + 1);
    assert_eq!(
        create(&src, &archive, &RUN).unwrap_err().kind(),
        FileTooLarge
    );
    assert!(!archive.exists());
    resize(4 << 20);
    // Rust heap for one 4 MiB record, excluding the two stack transfer
    // buffers, temporary files, fixture setup and filesystem caches.
    let usage = allocation_counter::measure(|| {
        create(&src, &archive, &RUN).unwrap();
        preview(&dst, &archive, &RUN).unwrap().apply(&RUN).unwrap();
    });
    assert!(usage.bytes_max < 256 * 1024, "{usage:?}");
    assert_eq!(dst.path(NOTE).unwrap().metadata().unwrap().len(), 4 << 20);
}
