use super::*;
use std::{
    format,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Card(PathBuf);

impl Card {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sinopia-profile-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("Sinopia").join(FILE)
    }

    fn save(&self) {
        save(
            &self.0,
            " Reading room ",
            "https://books-2:8443",
            "reader@example.test",
            true,
        )
        .unwrap();
    }

    fn check(&self) {
        let p = load(&self.0).unwrap().unwrap();
        assert_eq!(p.ssid, " Reading room ");
        assert_eq!(p.origin, "https://books-2:8443");
        assert_eq!(p.user, "reader@example.test");
        assert!(p.bookorbit);
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn only_explicit_save_creates_state_and_only_four_fields_survive() {
    let card = Card::new();
    assert!(load(&card.0).unwrap().is_none());
    forget(&card.0).unwrap();
    assert_eq!(fs::read_dir(&card.0).unwrap().count(), 0);
    card.save();
    card.check();
    let fields = "x4sync1\n1\n Reading room \nhttps://books-2:8443\nreader@example.test";
    assert_eq!(
        fs::read_to_string(card.file()).unwrap(),
        format!("{fields}\n{:08x}\n", crc32fast::hash(fields.as_bytes()))
    );
    let dir = card.0.join("Sinopia");
    assert_eq!(fs::read_dir(&card.0).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    let name = "s".repeat(32);
    let user = "u".repeat(256);
    let host = format!(
        "https://{}.{}.{}",
        "a".repeat(63),
        "b".repeat(63),
        "c".repeat(24)
    );
    assert_eq!(host.len(), 160);
    save(&card.0, &name, &host, &user, false).unwrap();
    let p = load(&card.0).unwrap().unwrap();
    assert_eq!(
        (p.ssid, p.origin, p.user, p.bookorbit),
        (name, host, user, false)
    );
    assert!(card.file().metadata().unwrap().len() <= MAX as u64);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn reset_before_each_fat_rename_never_publishes_the_draft() {
    let card = Card::new();
    card.save();
    let path = card.file();
    let backup = path.with_extension("bak");
    let draft = path.with_extension("new");
    let old = fs::read(&path).unwrap();
    save(
        &card.0,
        "Other",
        "https://Books.example.ts.net:65535/",
        "other",
        false,
    )
    .unwrap();
    let new = fs::read(&path).unwrap();
    fs::rename(&path, &draft).unwrap();
    assert!(load(&card.0).unwrap().is_none());
    fs::write(&path, &old).unwrap();
    card.check();
    fs::rename(&path, &backup).unwrap();
    card.check();
    assert!(!path.exists());
    assert_eq!(fs::read(&draft).unwrap(), new);
    fs::write(&path, &new[..new.len() / 2]).unwrap();
    card.check();
    // Retry after a torn primary. The valid backup survives until publish.
    save(
        &card.0,
        "Other",
        "https://Books.example.ts.net:65535/",
        "other",
        false,
    )
    .unwrap();
    assert_eq!(fs::read(&path).unwrap(), new);
    assert!(!backup.exists() && !draft.exists());
    fs::write(&backup, &old).unwrap();
    let p = load(&card.0).unwrap().unwrap();
    assert_eq!(p.ssid, "Other");
    assert!(!p.bookorbit);
}

#[test]
fn corrupted_records_and_invalid_fields_never_prefill_the_form() {
    let card = Card::new();
    card.save();
    let path = card.file();
    let original = fs::read(&path).unwrap();
    for end in 0..original.len() {
        assert!(decode(&original[..end]).is_none());
    }
    let mut damaged = original.clone();
    damaged[12] ^= 1;
    for bytes in [damaged, std::vec![0xff; 64], std::vec![b'x'; MAX+1]] {
        fs::write(&path, &bytes).unwrap();
        assert!(load(&card.0).unwrap().is_none());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    for fields in [
        "x4sync2\n1\nRoom\nhttps://reader\nu",
        "x4sync1\n2\nRoom\nhttps://reader\nu",
        "x4sync1\n0\nRoom\nhttps://reader\nu\nextra",
        "x4sync1\n1\nRoom\nhttps://user@reader.test\nu",
        "x4sync1\n0\nRoom\nhttps://reader.test/path\nu",
        "x4sync1\n0\nRoom\nhttps://reader\n user",
        "x4sync1\n0\nRoom\0\nhttps://reader\nu",
    ] {
        fs::write(
            &path,
            format!("{fields}\n{:08x}\n", crc32fast::hash(fields.as_bytes())),
        )
        .unwrap();
        assert!(load(&card.0).unwrap().is_none());
    }
}

#[test]
fn validation_precedes_rotation() {
    let card = Card::new();
    card.save();
    for bad in [
        "books",
        "http://books",
        "https://",
        "https://books:0",
        "https://books:01",
        "https://books:65536",
        "https://books:443:8443",
        "https://books?token=bad",
        "https://books/#fragment",
        "https://name:secret@books",
        "https://bad-.host",
        "https://-bad",
        "https://127.0.0.1",
        "https://123",
        "https://0x7f000001",
        "https://bad\nname",
        &format!("https://{}", "x".repeat(64)),
        &format!(
            "https://{}.{}.{}",
            "x".repeat(63),
            "y".repeat(63),
            "z".repeat(25)
        ),
    ] {
        assert_eq!(
            save(&card.0, "Test", bad, "reader", false)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput
        );
    }
    for (ssid, user) in [
        ("", "u"),
        ("   ", "u"),
        ("Café", "u"),
        ("room\r", "u"),
        (&"a".repeat(33), "u"),
        ("room", ""),
        ("room", " a"),
        ("room", "a "),
        ("room", "a\nb"),
        ("room", &"b".repeat(257)),
    ] {
        assert!(save(&card.0, ssid, "https://books", user, false).is_err());
    }
    card.check();
}

#[test]
fn forget_clears_all_slots_preserving_unrelated_state() {
    let card = Card::new();
    card.save();
    let path = card.file();
    let position = card.0.join("Sinopia/123.position");
    let unrelated = card.0.join("other.txt");
    fs::write(&position, b"2:1:0").unwrap();
    fs::write(&unrelated, b"other").unwrap();
    fs::copy(&path, path.with_extension("bak")).unwrap();
    fs::write(path.with_extension("new"), b"partial").unwrap();
    forget(&card.0).unwrap();
    forget(&card.0).unwrap();
    assert!(load(&card.0).unwrap().is_none());
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    assert_eq!(fs::read(position).unwrap(), b"2:1:0");
    assert_eq!(fs::read(unrelated).unwrap(), b"other");
}

#[cfg(unix)]
#[test]
fn redirected_records_and_staging_aliases_cannot_damage_other_files() {
    use std::os::unix::fs::symlink;
    let card = Card::new();
    let outside = Card::new();
    let dir = card.0.join("Sinopia");
    symlink(&outside.0, &dir).unwrap();
    assert!(load(&card.0).is_err());
    assert!(save(&card.0, "room", "https://books", "reader", true).is_err());
    assert!(forget(&card.0).is_err());
    assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 0);
    fs::remove_file(&dir).unwrap();
    card.save();
    let other = outside.0.join("original");
    fs::write(&other, b"untouched").unwrap();
    let staged = card.file().with_extension("new");
    for link in [false, true] {
        if link {
            symlink(&other, &staged).unwrap();
        } else {
            fs::hard_link(&other, &staged).unwrap();
        }
        assert!(save(&card.0, "room", "https://books", "reader", false).is_err());
        assert!(forget(&card.0).is_err());
        assert_eq!(fs::read(&other).unwrap(), b"untouched");
        card.check();
        fs::remove_file(&staged).unwrap();
    }
}

#[test]
fn saved_passwords_require_consent_and_survive_a_failed_check_or_torn_write() {
    use super::super::{Event, connect::Action};
    use sinopia_core::touch::Gesture;
    let card = Card::new();
    let id = Some([2, 3, 4, 5, 6, 7]);
    let mut f = Form::tailnet();
    card.save();
    restore(&card.0, &mut f, id);
    assert!(f.remember() && !f.save_passwords);
    assert_eq!(f.fields().1, "");
    assert_eq!(f.input(Event::Touch(Gesture::Tap(70, 590))), Action::Redraw);
    assert!(f.save_passwords);
    assert!(save_form(&card.0, &f, id).is_err());
    card.check();
    let wifi = "w".repeat(63);
    let sync = "s".repeat(512);
    let user = "u".repeat(256);
    let host = format!("https://{}.{}.ts.net:65535", "a".repeat(63), "b".repeat(63));
    let name = "n".repeat(32);
    assert!(f.recall([&name, &wifi, &host, &user, &sync], false));
    assert!(save_form(&card.0, &f, None).is_err());
    save_form(&card.0, &f, id).unwrap();
    let path = card.file();
    let bytes = fs::read(&path).unwrap();
    assert!(bytes.len() <= FULL_MAX);
    assert!(
        bytes[HEADER.len()..bytes.len() - 4]
            .iter()
            .all(|b| *b >= 128)
    );
    let mut other = Form::tailnet();
    restore(&card.0, &mut other, Some([2, 3, 4, 5, 6, 8]));
    assert!(!other.remember());
    assert!(other.fields().1.is_empty() && other.fields().4.is_empty());
    for n in 0..bytes.len() {
        let mut truncated = bytes[..n].to_vec();
        assert!(parse(&mut truncated, id).unwrap().is_none());
    }
    fs::rename(&path, path.with_extension("bak")).unwrap();
    fs::write(&path, &bytes[..100]).unwrap();
    let mut after = Form::tailnet();
    restore(&card.0, &mut after, id);
    assert!(after.save_passwords && !after.bookorbit());
    assert_eq!(after.fields(), f.fields());
    save_form(&card.0, &after, id).unwrap();
    assert_eq!(bytes, fs::read(&path).unwrap());
    assert!(!path.with_extension("bak").exists());
    forget(&card.0).unwrap();
    assert!(load_for(&card.0, id).unwrap().is_none());
}

#[test]
fn server_route_round_trips_with_names_and_masked_profiles() {
    use super::super::{Event, connect::Action};
    use crate::waveshare::Button;
    let id = Some([2, 3, 4, 5, 6, 7]);
    for (origin, private) in [
        ("https://books.example:8443", false),
        ("https://books:8443", true),
        ("https://books.tail.TS.NET:8443/", true),
    ] {
        for bookorbit in [true, false] {
            let card = Card::new();
            save(&card.0, "demo", origin, "user", bookorbit).unwrap();
            let mut form = Form::tailnet();
            restore(&card.0, &mut form, id);
            assert_eq!(form.uses_tailnet(), private);
            assert_eq!(form.bookorbit(), bookorbit);
            assert_eq!(form.input(Event::Button(Button::Middle)), Action::Redraw);
            assert!(form.recall(["demo", "password", origin, "user", "fixture"], bookorbit));
            save_form(&card.0, &form, id).unwrap();
            let saved = fs::read(card.file()).unwrap();
            for (mut next, supported) in [(Form::default(), !private), (Form::tailnet(), true)] {
                restore(&card.0, &mut next, id);
                if supported {
                    assert_eq!(next.uses_tailnet(), private);
                    assert_eq!(next.fields(), form.fields());
                    assert_eq!(next.bookorbit(), bookorbit);
                    assert_eq!(next.input(Event::Button(Button::Middle)), Action::Check);
                } else {
                    assert_eq!(next.fields(), ("", "", "", "", ""));
                    assert!(next.message.is_some());
                }
            }
            assert_eq!(fs::read(card.file()).unwrap(), saved);
        }
    }
}

#[test]
fn catalog_can_reuse_the_network_but_never_the_sync_account() {
    let card = Card::new();
    let device = Some([1, 3, 5, 7, 9, 11]);
    let mut sync = Form::tailnet();
    sync.can_save_passwords = true;
    assert!(sync.recall(
        [
            "room",
            "password",
            "https://reader",
            "sync-user",
            "sync-key"
        ],
        true
    ));
    save_form(&card.0, &sync, device).unwrap();
    let bytes = fs::read(card.file()).unwrap();
    let mut catalog = Form::tailnet();
    catalog.catalog = true;
    restore(&card.0, &mut catalog, device);
    assert_eq!(
        catalog.fields(),
        ("room", "password", "https://reader", "", "")
    );
    assert!(!catalog.remember());
    assert!(catalog.recall(
        ["room", "password", "https://reader", "library", "opds-key"],
        true
    ));
    save_form(&card.0, &catalog, device).unwrap();
    let mut other = Form::tailnet();
    other.catalog = true;
    restore(&card.0, &mut other, device);
    assert_eq!(other.fields(), catalog.fields());
    assert!(other.catalog && other.uses_tailnet());
    let path = card.0.join("Sinopia/x4opds.txt");
    fs::write(&path, &bytes).unwrap();
    assert!(load_account(&card.0, device, true).unwrap().is_none());
    forget_account(&card.0, true).unwrap();
    assert!(!path.exists());
    assert_eq!(fs::read(card.file()).unwrap(), bytes);
}

mod wifi_store;

#[test]
fn public_catalog_and_password_opt_out_survive_reopening_independently() {
    use super::super::{
        Event,
        connect::{Action, Mode},
    };
    use sinopia_core::touch::Gesture;
    let tap = |x, y| Event::Touch(Gesture::Tap(x, y));
    let card = Card::new();
    let device = Some([2; 6]);
    for catalog in [false, true] {
        let mut form = Form::default();
        form.catalog = catalog;
        form.can_save_passwords = true;
        assert!(form.recall(["", "", "https://reader.test", "name", "secret"], false));
        form.configure(Mode::Account, false);
        assert_eq!(form.input(tap(350, 704)), Action::Redraw);
        assert_eq!(
            form.input(if catalog {
                tap(112, 416)
            } else {
                tap(112, 498)
            }),
            Action::Redraw
        );
        assert_eq!(form.input(tap(350, 704)), Action::Check);
        save_form(&card.0, &form, device).unwrap();
    }
    for catalog in [true, false] {
        let mut form = Form::default();
        form.catalog = catalog;
        restore(&card.0, &mut form, device);
        form.configure(Mode::Run, false);
        assert!(form.saved);
        assert_eq!(
            form.fields(),
            (
                "",
                "",
                "https://reader.test",
                if catalog { "" } else { "name" },
                ""
            )
        );
        assert_eq!(form.public_catalog(), catalog);
        assert_eq!(form.ready(), catalog);
        assert!(!form.save_passwords);
    }
    assert!(decode_saved(b"4\n\nhttps://reader.test\n\n\n", false).is_none());
}
