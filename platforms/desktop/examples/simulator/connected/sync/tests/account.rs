//! Exercise the public setup calls against a disposable KOReader account.
use super::*;
const ACCOUNT: (&str, &str) = ("private-user", "private-password");
const KEY: &str = "53676ed7c7a45eb17d23b33ab46a59ef";

fn account_response(index: usize, request: &str) -> String {
    // The fixture checks the account name, exact BookOrbit route and absence
    // of OPDS Authorization. Also check the key and forbid any upload.
    assert!(request.starts_with("GET "));
    let key = format!("x-auth-key: {KEY}");
    assert!(request.lines().any(|line| line.eq_ignore_ascii_case(&key)));
    response(index, request)
}

fn safe(text: &str) {
    for secret in [ACCOUNT.0, ACCOUNT.1, KEY, "private-server-field", "http://"] {
        assert!(!text.contains(secret));
    }
}

#[test]
fn check_only_authorizes_once_and_never_follows_redirects() {
    let cancel = Cancellation::default();
    let count = fixture(account_response, |origin| {
        check(origin, ACCOUNT, &cancel).unwrap()
    });
    assert_eq!(count, 1);

    for (status, kind) in [
        ("401 Unauthorized", ErrorKind::PermissionDenied),
        ("403 Forbidden", ErrorKind::PermissionDenied),
        ("200 OK", ErrorKind::InvalidData),
        ("307 Temporary Redirect", ErrorKind::NotConnected),
    ] {
        let count = fixture(
            |index, request| {
                assert_eq!(index, 0);
                account_response(index, request);
                reply(status, "private-server-field").replace(
                    "Connection: close",
                    "Connection: close\r\nLocation: /do-not-follow",
                )
            },
            |origin| {
                let error = check(origin, ACCOUNT, &cancel).unwrap_err();
                assert_eq!(error.kind(), kind);
                safe(&error.to_string());
            },
        );
        assert_eq!(count, 1);
    }
}

#[test]
fn bad_origins_empty_accounts_and_cancellation_do_not_connect() {
    let count = fixture(
        |_, _| panic!("unexpected connection"),
        |origin| {
            let cancel = Cancellation::default();
            for bad in [
                format!("{origin}/api/v1/koreader"),
                format!("{origin}?key={KEY}"),
                origin.replace("://", "://private-user:private-password@"),
            ] {
                let error = check(&bad, ACCOUNT, &cancel).unwrap_err();
                assert_eq!(error.kind(), ErrorKind::InvalidInput);
                safe(&error.to_string());
            }
            let card = Card::new();
            for credentials in [("", ACCOUNT.1), (ACCOUNT.0, "")] {
                let error = check(origin, credentials, &cancel).unwrap_err();
                assert_eq!(error.kind(), ErrorKind::PermissionDenied);
                let note = review_account(
                    origin,
                    &card.epub,
                    card.root.path(),
                    true,
                    None,
                    &cancel,
                    credentials,
                    &mut |_, _| panic!("unauthenticated review"),
                )
                .unwrap();
                safe(&note);
                assert!(note.contains("password"));
            }
            cancel.cancel();
            assert_eq!(
                check(origin, ACCOUNT, &cancel).unwrap_err().kind(),
                ErrorKind::Interrupted
            );
        },
    );
    assert_eq!(count, 0);
}

#[test]
fn unknown_pointer_previews_an_estimate_without_sending_or_saving() {
    let card = Card::new();
    let count = fixture(account_response, |origin| {
        let note = review_account(
            origin,
            &card.epub,
            card.root.path(),
            false,
            None,
            &Cancellation::default(),
            ACCOUNT,
            &mut |details, items| {
                assert_eq!(items, ["Keep", "Jump near this % locally"]);
                let text = details.join(" ");
                safe(&text);
                assert!(text.contains("Remote 3.00%") && text.contains("Approximate"));
                assert!(text.contains("went missing") && text.contains("Upload disabled"));
                Ok(0)
            },
        )
        .unwrap();
        assert!(note.contains("Kept"));
    });
    assert_eq!(count, 2);
    assert_eq!(fs::read(&card.save).unwrap(), b"2:1:439");
}

#[test]
fn explicit_review_has_no_push_or_event_time_and_rechecks_before_restore() {
    for stale in [false, true] {
        let card = Card::new();
        let mut menus = 0;
        let count = fixture(
            |index, request| {
                if index == 2 && stale {
                    fs::write(&card.save, "2:0:55").unwrap();
                }
                account_response(index, request)
            },
            |origin| {
                let note = review_account(
                    origin,
                    &card.epub,
                    card.root.path(),
                    true,
                    Some(&card.map),
                    &Cancellation::default(),
                    ACCOUNT,
                    &mut |details, items| {
                        menus += 1;
                        let text = details.join(" ");
                        safe(&text);
                        if menus == 1 {
                            assert_eq!(items, ["Keep", "Use remote"]);
                            assert!(text.contains("Event order unknown"));
                        } else {
                            assert_eq!(items, ["Keep", "Undo"]);
                            assert_eq!(fs::read(&card.save).unwrap(), b"2:0:54");
                        }
                        Ok(1)
                    },
                )
                .unwrap();
                safe(&note);
                assert!(note.contains(if stale { "changed" } else { "Restored" }));
            },
        );
        assert_eq!(count, 3);
        assert_eq!(menus, if stale { 1 } else { 2 });
        assert_eq!(
            fs::read_to_string(&card.save).unwrap(),
            if stale { "2:0:55" } else { "2:1:439" }
        );
    }
}

#[test]
fn in_app_set_now_checks_the_remote_again_and_sends_the_local_epub_pointer() {
    let card = Card::new();
    let count = fixture(
        |index, request| {
            if index < 3 {
                let body = account_response(index, request);
                if index == 0 {
                    return body;
                }
                return reply(
                    "200 OK",
                    &format!(
                        r#"{{"document":"{DIGEST}","progress":"/body/DocFragment[2]/body/p[1]/em/text().0","percentage":0.03}}"#
                    ),
                );
            }
            assert_eq!(index, 3);
            assert!(request.starts_with("PUT /api/v1/koreader/syncs/progress HTTP/"));
            assert!(request.contains("/DocFragment[3]/"));
            assert!(request.contains(r#""device_id":"sinopia-"#));
            assert!(request.contains(r#""timestamp":"#));
            assert!(!request.contains(r#""timestamp":0"#));
            assert!(!request.contains("private-password"));
            reply(
                "200 OK",
                &format!(r#"{{"document":"{DIGEST}","timestamp":300}}"#),
            )
        },
        |origin| {
            let note = review_account(
                origin,
                &card.epub,
                card.root.path(),
                true,
                None,
                &Cancellation::default(),
                ACCOUNT,
                &mut |details, items| {
                    assert_eq!(items, ["Keep", "Use remote", "Set BookOrbit to local now"]);
                    let text = details.join(" ");
                    safe(&text);
                    assert!(text.contains("need the other key"));
                    assert!(text.contains("sea went missing") && text.contains("new event"));
                    Ok(2)
                },
            )
            .unwrap();
            assert!(note.contains("acknowledged"));
        },
    );
    assert_eq!(count, 4);
    assert_eq!(fs::read(&card.save).unwrap(), b"2:1:439");
}

#[test]
fn interactive_fat_review_keeps_large_archives_off_the_heap_even_with_a_map() {
    use sinopia_kosync::Document;
    use std::{fs::File, process::Command};

    // A chapter too large to collect on FAT, plus an 8 MiB stored asset.
    // Only the thread running the review is measured. This excludes fixture
    // generation, the loopback peer, the OS file cache and the stack.
    let mut card = Card::new();
    let original = card.root.path().join("original.epub");
    fs::rename(&card.epub, &original).unwrap();
    assert!(
        Command::new("python3")
            .args([
                "-c",
                r#"
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as src, zipfile.ZipFile(sys.argv[2], 'w') as z:
    for name in src.namelist():
        if name == "OPS/text/part 3.xhtml":
            xml = b"<html><body><p>" + b"word " * 200000 + b"end</p></body></html>"
            z.writestr(name, xml, zipfile.ZIP_DEFLATED)
        else:
            z.writestr(name, src.read(name))
    with z.open("OPS/large.bin", 'w') as asset:
        for _ in range(128):
            asset.write(bytes(65536))
"#
            ])
            .arg(&original)
            .arg(&card.epub)
            .status()
            .unwrap()
            .success()
    );
    assert!(fs::metadata(&card.epub).unwrap().len() > 8 << 20);
    let document = Document::fingerprint(File::open(&card.epub).unwrap()).unwrap();
    let digest = document.digest();
    let publication = sinopia_core::Publication::with_limits(
        sinopia_storage::FileReader::from(File::open(&card.epub).unwrap()),
        sinopia_core::EpubLimits::embedded(),
    )
    .unwrap();
    assert!(matches!(
        publication.open_chapter(2),
        Err(sinopia_core::EpubError::Limit)
    ));
    let id = publication.book_id().to_string();
    let save = card.root.path().join(format!("{id}.position"));
    fs::rename(&card.save, &save).unwrap();
    card.save = save;
    fs::write(
        &card.map,
        MAP.replace(DIGEST, digest).replace("9ad7e5a436520384", &id),
    )
    .unwrap();
    for map in [None, Some(card.map.as_path())] {
        let count = fixture(
            |index, request| {
                let verified = account_response(index, &request.replace(digest, DIGEST));
                if index == 0 {
                    return verified;
                }
                let pointer = if map.is_some() {
                    "/fixture/remote"
                } else {
                    "/body/DocFragment[2]/body/p[1]/em/text().0"
                };
                reply(
                    "200 OK",
                    &format!(
                        r#"{{"document":"{digest}","progress":"{pointer}","percentage":0.03}}"#
                    ),
                )
            },
            |origin| {
                let mut menus = 0;
                let measured = allocation_counter::measure(|| {
                    let message = review_account(
                        origin,
                        &card.epub,
                        card.root.path(),
                        true,
                        map,
                        &Cancellation::default(),
                        ACCOUNT,
                        &mut |details, choices| {
                            menus += 1;
                            if menus == 1 {
                                assert_eq!(choices[1], "Use remote");
                                // 1,055 scalars before the local anchor in the enlarged book.
                                assert!(details.join(" ").contains("Local 0.11%"));
                                if map.is_none() {
                                    assert!(details.join(" ").contains("sea went missing"));
                                }
                            } else {
                                assert_eq!(choices, ["Keep", "Undo"]);
                                assert_eq!(fs::read(&card.save).unwrap(), b"2:0:54");
                            }
                            Ok(1)
                        },
                    )
                    .unwrap();
                    assert!(message.contains("Restored"), "{message}");
                });
                assert_eq!(menus, 2);
                println!(
                    "FAT review with TSV={} peak Rust heap {} bytes",
                    map.is_some(),
                    measured.bytes_max
                );
                assert!(measured.bytes_max < 512 * 1024);
            },
        );
        assert_eq!(count, 3);
        assert_eq!(fs::read(&card.save).unwrap(), b"2:1:439");
        assert_eq!(
            fs::read(card.save.with_extension("bak")).unwrap(),
            b"2:0:54"
        );
    }
}

#[test]
fn replacement_or_truncation_at_confirmation_blocks_restore_and_set_now() {
    for choice in [1, 2] {
        for replace in [false, true] {
            let card = Card::new();
            let count = fixture(
                |index, request| {
                    let auth = account_response(index, request);
                    if index == 0 {
                        return auth;
                    }
                    if index == 2 {
                        if replace {
                            // Same bytes and both IDs. The reviewed file is gone.
                            fs::rename(&card.epub, card.root.path().join("prior.epub")).unwrap();
                            fs::write(&card.epub, BOOK).unwrap();
                        } else {
                            fs::File::options()
                                .write(true)
                                .open(&card.epub)
                                .unwrap()
                                .set_len(32)
                                .unwrap();
                        }
                    }
                    reply(
                        "200 OK",
                        &format!(
                            r#"{{"document":"{DIGEST}","progress":"/body/DocFragment[2]/body/p[1]/em/text().0","percentage":0.03}}"#
                        ),
                    )
                },
                |origin| {
                    let note = review_account(
                        origin,
                        &card.epub,
                        card.root.path(),
                        true,
                        None,
                        &Cancellation::default(),
                        ACCOUNT,
                        &mut |_, choices| {
                            assert_eq!(
                                choices,
                                ["Keep", "Use remote", "Set BookOrbit to local now"]
                            );
                            Ok(choice)
                        },
                    )
                    .unwrap();
                    assert!(note.contains("changed"), "{note}");
                },
            );
            assert_eq!(count, 3);
            assert_eq!(fs::read(&card.save).unwrap(), b"2:1:439");
            assert!(!card.save.with_extension("bak").exists());
            assert!(!card.save.with_extension("new").exists());
        }
    }
}
