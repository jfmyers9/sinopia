//! Disposable local BookOrbit endpoint. Attestation is simulated only in
//! temporary test files. Never read a user's sync settings or mutate the environment.
mod account;

use super::*;
use session::transport::tests::{fixture, reply};
use std::{fs, path::PathBuf};
use tempfile::TempDir;

const BOOK: &[u8] = include_bytes!("../../../../tests/fixtures/the-tide-clock.epub");
const DIGEST: &str = "cb7cb42d05988b4a87504f2163a6af36";
const MAP: &str = concat!(
    "sinopia-kosync\t1\tclient-verified\t9ad7e5a436520384\tcb7cb42d05988b4a87504f2163a6af36\n",
    "chapter\tbyte\txpointer\texcerpt\n",
    "0\t54\t/fixture/remote\tsea went missing\n",
    "1\t439\t/fixture/local\tneed the other key\n",
);

struct Card {
    root: TempDir,
    epub: PathBuf,
    save: PathBuf,
    map: PathBuf,
}

impl Card {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let epub = root.path().join("renamed.epub");
        let save = root.path().join("9ad7e5a436520384.position");
        let map = root.path().join("test.tsv");
        fs::write(&epub, BOOK).unwrap();
        fs::write(&save, "2:1:439").unwrap();
        fs::write(&map, MAP).unwrap();
        Self {
            root,
            epub,
            save,
            map,
        }
    }

    fn options<'a>(&'a self, origin: &'a str, fat: bool) -> Options<'a> {
        bookorbit(origin, &self.epub, self.root.path(), fat, Some(&self.map))
    }
}

fn settings(key: &str) -> Result<String, env::VarError> {
    Ok(match key {
        "SINOPIA_SYNC_USER" => "private-user",
        "SINOPIA_SYNC_PASSWORD" => "private-password",
        "SINOPIA_SYNC_DEVICE_ID" => "private-device",
        "SINOPIA_SYNC_MODIFIED" => "200",
        _ => panic!("unexpected setting"),
    }
    .into())
}

fn response(index: usize, request: &str) -> String {
    let path = "/api/v1/koreader";
    let headers = request
        .split_once("\r\n\r\n")
        .unwrap()
        .0
        .to_ascii_lowercase();
    assert!(
        headers.contains("\r\nx-auth-user: private-user\r\n")
            || headers.ends_with("x-auth-user: private-user")
    );
    assert!(!headers.contains("authorization:") && !headers.contains("private-password"));
    let body = match index {
        0 => {
            assert!(request.starts_with(&format!("GET {path}/users/auth HTTP/")));
            r#"{"authorized":"OK"}"#.to_owned()
        }
        1 | 2 => {
            assert!(request.starts_with(&format!("GET {path}/syncs/progress/{DIGEST} HTTP/")));
            format!(
                r#"{{"document":"{DIGEST}","progress":"/fixture/remote","percentage":0.03,"device":"private-server-field","timestamp":100}}"#
            )
        }
        3 => {
            assert!(request.starts_with(&format!("PUT {path}/syncs/progress HTTP/")));
            assert!(request.contains(r#""progress":"/fixture/local""#));
            assert!(request.contains(r#""device_id":"private-device""#));
            assert!(request.contains(r#""timestamp":200"#));
            format!(r#"{{"document":"{DIGEST}","timestamp":201}}"#)
        }
        _ => panic!("unexpected replay"),
    };
    reply("200 OK", &body)
}

#[test]
fn verified_decisions_include_immediate_undo_on_both_stores() {
    for fat in [true, false] {
        for (choice, undo, count, expected) in [
            (0, false, 2, "Kept"),
            (1, false, 3, "Saved"),
            (1, true, 3, "Restored"),
            (2, false, 4, "acknowledged"),
        ] {
            let card = Card::new();
            let mut menus = 0;
            let requests = fixture(response, |origin| {
                let mut ask = |details: &[String], items: &[&str]| {
                    menus += 1;
                    let text = details.join(" ");
                    assert!(!text.contains("private-") && !text.contains("/fixture/"));
                    if menus == 1 {
                        assert!(text.contains("Local 56.12%  ·  Chapter 2"));
                        assert!(text.contains("Remote 3.00%  ·  Chapter 1"));
                        assert!(text.contains("older"));
                        assert_eq!(items, ["Keep", "Use remote", "Push local"]);
                        Ok(choice)
                    } else {
                        assert_eq!(fs::read(&card.save).unwrap(), b"2:0:54");
                        assert_eq!(items, ["Keep", "Undo"]);
                        Ok(usize::from(undo))
                    }
                };
                let message = run(
                    card.options(origin, fat),
                    &Cancellation::default(),
                    &mut ask,
                    settings,
                )
                .unwrap();
                assert!(
                    message.contains(expected) && !message.contains("private-"),
                    "{message}"
                );
            });
            assert_eq!(requests, count);
            assert_eq!(menus, if choice == 1 { 2 } else { 1 });
            let used = choice == 1 && !undo;
            assert_eq!(
                fs::read_to_string(&card.save).unwrap(),
                if used { "2:0:54" } else { "2:1:439" }
            );
            let backup = card.save.with_extension("bak");
            assert_eq!(backup.exists(), fat && choice == 1);
            if backup.exists() {
                assert_eq!(
                    fs::read_to_string(backup).unwrap(),
                    if undo { "2:0:54" } else { "2:1:439" }
                );
            }
            assert!(!card.save.with_extension("new").exists());
        }
    }
}

#[test]
fn a_bad_menu_index_cannot_apply_an_estimate_or_bypass_an_explicit_map() {
    for missing in [true, false] {
        let card = Card::new();
        fs::write(
            &card.map,
            MAP.replace("/fixture/remote", "/fixture/another"),
        )
        .unwrap();
        let count = fixture(response, |origin| {
            let mut options = card.options(origin, true);
            if missing {
                options.map = None;
            }
            let message = run(
                options,
                &Cancellation::default(),
                &mut |details, items| {
                    let text = details.join(" ");
                    assert!(text.contains("Remote 3.00%"));
                    if missing {
                        assert_eq!(items, ["Keep", "Jump near this % locally"]);
                        assert!(text.contains("Approximate") && text.contains("Upload disabled"));
                    } else {
                        assert_eq!(items, ["Keep"]);
                        assert!(text.contains("Remote is unmapped"));
                    }
                    Ok(99)
                },
                settings,
            )
            .unwrap();
            assert!(message.contains("Kept"));
        });
        assert_eq!(count, 2);
        assert_eq!(fs::read(&card.save).unwrap(), b"2:1:439");
        assert!(!card.save.with_extension("bak").exists());
    }
}

#[test]
fn synthetic_map_and_invalid_origin_fail_before_authentication() {
    let card = Card::new();
    fs::write(
        &card.map,
        include_bytes!("../../../../../../tools/koreader/synthetic.tsv"),
    )
    .unwrap();
    let count = fixture(
        |_, _| panic!("unexpected authentication"),
        |origin| {
            let message = run(
                card.options(origin, false),
                &Cancellation::default(),
                &mut |_, _| panic!(),
                settings,
            )
            .unwrap();
            assert!(message.contains("Invalid passage map"));
            let message = review(
                "https://private-user@invalid.test",
                &card.epub,
                card.root.path(),
                false,
                None,
                &Cancellation::default(),
                &mut |_, _| panic!(),
            )
            .unwrap();
            assert!(message.contains("origin") && !message.contains("private-user"));
        },
    );
    assert_eq!(count, 0);
}

#[test]
fn changes_during_confirmation_block_both_writes() {
    for choice in [1, 2] {
        for changed in ["remote", "save", "map"] {
            let card = Card::new();
            let count = fixture(
                |index, request| {
                    let result = response(index, request);
                    if index == 2 {
                        match changed {
                            "remote" => {
                                return result.replace("timestamp\":100", "timestamp\":101");
                            }
                            "save" => fs::write(&card.save, "2:0:55").unwrap(),
                            "map" => fs::write(
                                &card.map,
                                MAP.replace("/fixture/local", "/fixture/other"),
                            )
                            .unwrap(),
                            _ => unreachable!(),
                        }
                    }
                    result
                },
                |origin| {
                    let message = run(
                        card.options(origin, true),
                        &Cancellation::default(),
                        &mut |_, _| Ok(choice),
                        settings,
                    )
                    .unwrap();
                    assert!(message.contains("changed"), "{message}");
                },
            );
            assert_eq!(count, 3);
            assert_eq!(
                fs::read_to_string(&card.save).unwrap(),
                if changed == "save" {
                    "2:0:55"
                } else {
                    "2:1:439"
                }
            );
            assert!(!card.save.with_extension("bak").exists());
        }
    }
}

#[test]
fn stale_undo_preserves_newer_turn_and_display_errors_propagate() {
    for fail_at in [0, 1, 2] {
        let card = Card::new();
        let count = fixture(response, |origin| {
            let mut menus = 0;
            let result = run(
                card.options(origin, false),
                &Cancellation::default(),
                &mut |_, _| {
                    menus += 1;
                    if menus == fail_at {
                        return Err(io::ErrorKind::BrokenPipe.into());
                    }
                    if menus == 2 {
                        fs::write(&card.save, "2:0:55").unwrap();
                    }
                    Ok(1)
                },
                settings,
            );
            if fail_at == 0 {
                assert!(result.unwrap().contains("changed"));
            } else {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
            }
        });
        assert_eq!(count, if fail_at == 1 { 2 } else { 3 });
        assert_eq!(
            fs::read_to_string(&card.save).unwrap(),
            ["2:0:55", "2:1:439", "2:0:54"][fail_at]
        );
    }
}

#[test]
fn missing_event_time_blocks_push_and_rejected_auth_never_opens_a_menu() {
    let card = Card::new();
    let count = fixture(response, |origin| {
        let message = run(
            card.options(origin, true),
            &Cancellation::default(),
            &mut |details, items| {
                assert_eq!(items, ["Keep", "Use remote"]);
                assert!(details.join(" ").contains("Event order unknown"));
                Ok(2)
            },
            |key| {
                if key == "SINOPIA_SYNC_MODIFIED" {
                    Err(env::VarError::NotPresent)
                } else {
                    settings(key)
                }
            },
        )
        .unwrap();
        assert!(message.contains("Kept"));
    });
    assert_eq!(count, 2);
    let count = fixture(
        |_, _| reply("401 Unauthorized", "private-server-field"),
        |origin| {
            let message = run(
                card.options(origin, true),
                &Cancellation::default(),
                &mut |_, _| panic!("unauthorized"),
                settings,
            )
            .unwrap();
            assert!(message.contains("password") && !message.contains("private-"));
        },
    );
    assert_eq!(count, 1);
    assert_eq!(fs::read(&card.save).unwrap(), b"2:1:439");
}

#[cfg(unix)]
#[test]
fn selected_map_cannot_follow_a_retargeted_link_or_be_a_fat_sidecar() {
    use std::os::unix::fs::symlink;
    let card = Card::new();
    let link = card.root.path().join("map-link");
    let other = card.root.path().join("another.tsv");
    fs::write(&other, MAP).unwrap();
    symlink(&card.map, &link).unwrap();
    let count = fixture(response, |origin| {
        let mut options = card.options(origin, true);
        options.map = Some(&link);
        let result = run(
            options,
            &Cancellation::default(),
            &mut |_, _| {
                fs::remove_file(&link).unwrap();
                symlink(&other, &link).unwrap();
                Ok(1)
            },
            settings,
        )
        .unwrap();
        assert!(result.contains("changed"));
        let staged = card.save.with_extension("new");
        fs::write(&staged, MAP).unwrap();
        let mut options = card.options(origin, true);
        options.map = Some(&staged);
        let result = run(
            options,
            &Cancellation::default(),
            &mut |_, _| panic!(),
            settings,
        )
        .unwrap();
        assert!(result.contains("Unsafe"));
        assert_eq!(fs::read_to_string(staged).unwrap(), MAP);
    });
    assert_eq!(count, 2);
    assert_eq!(fs::read(&card.save).unwrap(), b"2:1:439");
}

#[test]
fn cancellation_at_the_menu_or_fresh_get_blocks_both_changes() {
    for fat in [true, false] {
        for selection in [1, 2] {
            for at_menu in [true, false] {
                let card = Card::new();
                let cancel = Cancellation::default();
                let count = fixture(
                    |index, request| {
                        assert!(index < 3, "cancelled review attempted a PUT");
                        if index == 2 {
                            cancel.cancel();
                        }
                        response(index, request)
                    },
                    |origin| {
                        let message = run(
                            card.options(origin, fat),
                            &cancel,
                            &mut |_, choices| {
                                assert_eq!(choices, ["Keep", "Use remote", "Push local"]);
                                if at_menu {
                                    cancel.cancel();
                                }
                                Ok(selection)
                            },
                            settings,
                        )
                        .unwrap();
                        assert!(
                            message.contains(if at_menu { "Kept" } else { "cancelled" }),
                            "{message}"
                        );
                    },
                );
                assert_eq!(count, if at_menu { 2 } else { 3 });
                assert_eq!(fs::read(&card.save).unwrap(), b"2:1:439");
                assert!(!card.save.with_extension("bak").exists());
                assert!(!card.save.with_extension("new").exists());
            }
        }
    }
}

#[test]
fn cancelled_undo_preserves_the_already_confirmed_save() {
    for fat in [false, true] {
        let card = Card::new();
        let cancel = Cancellation::default();
        let count = fixture(response, |origin| {
            let mut prompts = 0;
            let message = run(
                card.options(origin, fat),
                &cancel,
                &mut |_, choices| {
                    prompts += 1;
                    if prompts == 2 {
                        assert_eq!(choices, ["Keep", "Undo"]);
                        assert_eq!(fs::read(&card.save).unwrap(), b"2:0:54");
                        cancel.cancel();
                    }
                    Ok(1)
                },
                settings,
            )
            .unwrap();
            assert_eq!(prompts, 2);
            assert!(message.contains("Saved"), "{message}");
        });
        assert_eq!(count, 3);
        assert_eq!(fs::read(&card.save).unwrap(), b"2:0:54");
        if fat {
            assert_eq!(
                fs::read(card.save.with_extension("bak")).unwrap(),
                b"2:1:439"
            );
        }
        assert!(!card.save.with_extension("new").exists());
    }
}
