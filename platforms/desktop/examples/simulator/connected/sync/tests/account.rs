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
