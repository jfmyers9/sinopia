use super::*;
use std::fs;

#[test]
fn read_is_explicit_bookorbit_only_and_cannot_override_manual_flags() {
    for bad in [
        "kosync https://books.example book.epub state",
        "bookorbit https://books.example book.epub",
        "bookorbit https://books.example book.epub state verified.tsv",
        "bookorbit https://books.example book.epub state --fat",
        "bookorbit https://books.example --tailscale state",
        "bookorbit https://books.example --read state",
        "--tailscale bookorbit https://books.example book.epub state",
    ] {
        let args: Vec<_> = bad.split_whitespace().map(OsString::from).collect();
        assert_eq!(read(&args).unwrap_err(), HELP);
    }
    let args = ["bookorbit", "https://books.example", "book.epub", ""].map(OsString::from);
    assert_eq!(read(&args).unwrap_err(), HELP);
    let args = [
        "bookorbit",
        "https://private@books.example",
        "book.epub",
        "state",
    ]
    .map(OsString::from);
    let error = read(&args).unwrap_err();
    assert!(error.contains("origin") && !error.contains("private"));
    let args = [
        "bookorbit",
        "https://books.example",
        "book.epub",
        "state",
        "--read",
    ]
    .map(OsString::from);
    assert!(super::super::options(&args).is_err());
}

#[test]
fn only_the_matching_build_or_packaged_reader_is_used() {
    let dir = tempfile::tempdir().unwrap();
    let sync = dir.path().join("examples/sync");
    assert!(reader_path(&sync).is_none());
    let native = dir
        .path()
        .join(format!("sinopia{}", env::consts::EXE_SUFFIX));
    fs::write(&native, []).unwrap();
    assert_eq!(reader_path(&sync).unwrap(), native);
    assert_eq!(reader_path(&dir.path().join("sync")).unwrap(), native);
}

#[test]
fn launch_failure_skips_close() {
    let dir = tempfile::tempdir().unwrap();
    let missing = Command::new(dir.path().join("missing"));
    let result = run_session(missing, Ok(((), "ready".into())), |_| panic!("upload"));
    assert_eq!(result.unwrap_err(), BUILD);
}

#[cfg(unix)]
#[test]
fn native_subprocess_gets_only_the_book_and_save_and_gates_uploads() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let native = dir.path().join("sinopia");
    fs::write(
        &native,
        r#"#!/usr/bin/env python3
import os, pathlib, sys
assert sys.argv[1:] == ["--epub", "-a book; $HOME.epub"]
assert os.environ["SINOPIA_EXTERNAL_SYNC"] == "1"
assert os.environ["SINOPIA_PROGRESS_DIR"] == "state folder"
assert all(key not in os.environ for key in (
    "SINOPIA_SYNC_USER", "SINOPIA_SYNC_PASSWORD", "SINOPIA_SYNC_DEVICE_ID",
    "SINOPIA_SYNC_MODIFIED", "SINOPIA_OPDS_USER", "SINOPIA_OPDS_PASSWORD"))
pathlib.Path("state folder/ran").write_text("read")
sys.exit(int(os.environ["FIXTURE_EXIT"]))
"#,
    )
    .unwrap();
    fs::set_permissions(&native, fs::Permissions::from_mode(0o700)).unwrap();
    fs::create_dir(dir.path().join("state folder")).unwrap();
    let ran = dir.path().join("state folder/ran");
    let reader = |code: &str| {
        let mut command = Command::new(&native);
        command.current_dir(dir.path()).env("FIXTURE_EXIT", code);
        for key in [
            "SINOPIA_SYNC_USER",
            "SINOPIA_SYNC_PASSWORD",
            "SINOPIA_SYNC_DEVICE_ID",
            "SINOPIA_SYNC_MODIFIED",
            "SINOPIA_OPDS_USER",
            "SINOPIA_OPDS_PASSWORD",
            "SINOPIA_PROGRESS_DIR",
        ] {
            command.env(key, "disposable");
        }
        configure(
            command,
            Path::new("-a book; $HOME.epub"),
            Path::new("state folder"),
        )
    };
    let opening = || Ok((42, "ready".into()));
    let mut closed = false;
    run_session(reader("0"), opening(), |session| {
        assert_eq!(session, 42);
        assert!(ran.is_file());
        closed = true;
        Ok("synced".into())
    })
    .unwrap();
    assert!(closed);
    fs::remove_file(&ran).unwrap();
    let offline = Err::<((), String), _>("offline".into());
    run_session(reader("0"), offline, |_| panic!("offline upload")).unwrap();
    assert!(ran.is_file());
    fs::remove_file(&ran).unwrap();
    let result = run_session(reader("1"), opening(), |_| panic!("failed reader upload"));
    assert!(ran.is_file());
    assert!(result.unwrap_err().contains("No progress uploaded"));
    let conflict = run_session(reader("0"), opening(), |_| Err("changed".into())).unwrap_err();
    assert!(
        conflict.contains("changed") && conflict.contains("sync bookorbit ORIGIN EPUB STATE_DIR")
    );
}
