use super::*;
use crate::x4::connect::Networks;

const DEVICE: [u8; 6] = [2, 4, 6, 8, 10, 12];
const OTHER: [u8; 6] = [2, 4, 6, 8, 10, 13];

fn path(card: &Card) -> PathBuf {
    card.0.join("Sinopia/x4wifi.txt")
}

fn saved(card: &Card) -> wifi::Saved {
    wifi::load(&card.0, DEVICE).unwrap()
}

// Write pre-migration fixtures independently of how a new service is saved.
fn legacy(card: &Card, catalog: bool, name: &str, key: &str) -> PathBuf {
    let path = record(&card.0, true, catalog).unwrap();
    let mut bytes = if catalog { OPDS_HEADER } else { HEADER }.to_vec();
    let fields = format!("1\n{name}\nhttps://reader.test\naccount\n{key}\nservice-pass");
    bytes.extend_from_slice(fields.as_bytes());
    bytes.extend_from_slice(&crc32fast::hash(fields.as_bytes()).to_le_bytes());
    mask(&mut bytes[HEADER.len()..], DEVICE);
    publish(&card.0, &path, &bytes, false).unwrap();
    path
}

#[test]
fn cold_migration_and_forget_are_independent_of_both_service_logins() {
    let card = Card::new();
    let sync = legacy(&card, false, "Home", "home-pass");
    let catalog = legacy(&card, true, "School", "school-pass");
    let original = [fs::read(&sync).unwrap(), fs::read(&catalog).unwrap()];
    assert!(wifi::load(&card.0, OTHER).unwrap().names().next().is_none());
    assert!(!path(&card).exists());
    let list = saved(&card);
    assert!(list.names().eq(["Home", "School"]));
    assert!(list.password("Home") == Some("home-pass"));
    assert!(list.password("School") == Some("school-pass"));
    let encoded = fs::read(path(&card)).unwrap();
    for field in ["Home", "School", "school-pass", "home-pass", "service-pass"] {
        assert!(!encoded.windows(field.len()).any(|w| w == field.as_bytes()));
    }
    wifi::save(&card.0, DEVICE, "School", "updated-pass").unwrap();
    wifi::forget(&card.0, DEVICE, "Home").unwrap();
    let list = saved(&card);
    assert!(list.names().eq(["School"]));
    assert!(list.password("School") == Some("updated-pass"));
    wifi::forget(&card.0, DEVICE, "School").unwrap();
    wifi::materialize(&card.0, DEVICE).unwrap();
    assert!(saved(&card).names().next().is_none());
    assert!(path(&card).exists());
    for suffix in ["new", "bak"] {
        assert!(!path(&card).with_extension(suffix).exists());
    }
    assert!([fs::read(sync).unwrap(), fs::read(catalog).unwrap()] == original);
    for catalog in [true, false] {
        let p = load_account(&card.0, Some(DEVICE), catalog)
            .unwrap()
            .unwrap();
        assert!(p.passwords.unwrap().0[1] == "service-pass");
        assert!(p.bookorbit && p.user == "account");
    }
}

#[test]
fn materialize_preserves_both_networks_before_replacing_a_service_login() {
    let card = Card::new();
    let sync = legacy(&card, false, "Home", "home-pass");
    let catalog = legacy(&card, true, "School", "school-pass");
    fs::rename(&catalog, catalog.with_extension("bak")).unwrap();
    wifi::materialize(&card.0, DEVICE).unwrap();
    fs::remove_file(sync).unwrap();
    forget_account(&card.0, true).unwrap();
    legacy(&card, false, "", "");
    let list = saved(&card);
    assert!(list.names().eq(["Home", "School"]));
    assert!(list.password("Home") == Some("home-pass"));
    assert!(list.password("School") == Some("school-pass"));
    let login = load_account(&card.0, Some(DEVICE), false).unwrap().unwrap();
    assert!(login.ssid.is_empty() && login.passwords.unwrap().0[1] == "service-pass");
}

#[test]
fn names_only_do_not_migrate_and_an_explicit_empty_list_blocks_later_imports() {
    let card = Card::new();
    assert!(saved(&card).names().next().is_none());
    assert_eq!(fs::read_dir(&card.0).unwrap().count(), 0);
    card.save();
    assert!(saved(&card).names().next().is_none());
    assert!(!path(&card).exists());
    wifi::materialize(&card.0, DEVICE).unwrap();
    legacy(&card, true, "Old", "old-network");
    assert!(saved(&card).names().next().is_none());
    assert!(decode_saved(b"1\n\nhttps://reader.test\nlogin\n\nservice-key", false).is_some());
    for data in [
        &b"1\n\nhttps://reader.test\nlogin\nwifi-key\nservice-key"[..],
        b"1\nHome\nhttps://reader.test\nlogin\n\nservice-key",
        b"1\n\nhttps://reader.test\nlogin\n\n",
    ] {
        assert!(decode_saved(data, false).is_none());
    }
}

#[test]
fn preferred_visible_network_changes_across_locations_and_password_updates() {
    let card = Card::new();
    legacy(&card, false, " Home ", "first-home");
    legacy(&card, true, " Home ", "other-home");
    let list = saved(&card);
    assert!(list.names().eq([" Home "]));
    assert!(list.password(" Home ") == Some("first-home"));
    wifi::save(&card.0, DEVICE, "Office", "work-pass").unwrap();
    let mut visible = Networks::default();
    for name in [b"Home".as_slice(), b"office", b"unknown"] {
        visible.add(name).unwrap();
    }
    assert!(saved(&card).choose(&visible).is_none());
    visible.add(b" Home ").unwrap();
    assert!(saved(&card).choose(&visible) == Some(" Home "));
    visible.add(b"Office").unwrap();
    assert!(saved(&card).choose(&visible) == Some("Office"));
    wifi::save(&card.0, DEVICE, " Home ", "new-home").unwrap();
    let list = saved(&card);
    assert!(list.choose(&visible) == Some(" Home "));
    assert!(list.password(" Home ") == Some("new-home"));
    assert!(list.names().eq([" Home ", "Office"]));
    for catalog in [true, false] {
        forget_account(&card.0, catalog).unwrap();
    }
    assert!(saved(&card).names().eq([" Home ", "Office"]));
}

#[test]
fn five_maximum_entries_fit_and_invalid_updates_leave_the_file_untouched() {
    let card = Card::new();
    let name = |i| format!("{i:032}");
    let key = "w".repeat(63);
    for i in 0..6 {
        wifi::save(&card.0, DEVICE, &name(i), &key).unwrap();
    }
    let list = saved(&card);
    assert!(list.names().eq((1..6).rev().map(name)));
    assert!(list.password(&name(0)).is_none());
    let original = fs::read(path(&card)).unwrap();
    assert_eq!(original.len(), 497);
    for (ssid, password) in [
        ("   ", "password"),
        ("new\nline", "password"),
        ("café", "password"),
        (&"a".repeat(33), "password"),
        ("ok", "1234567"),
        ("ok", "1234567\0"),
        ("ok", &"x".repeat(64)),
    ] {
        assert!(wifi::save(&card.0, DEVICE, ssid, password).is_err());
    }
    assert!(wifi::forget(&card.0, DEVICE, "").is_err());
    assert!(fs::read(path(&card)).unwrap() == original);
}

#[test]
fn interrupted_update_recovers_only_committed_bytes_and_repairs_a_torn_primary() {
    let card = Card::new();
    let path = path(&card);
    let draft = path.with_extension("new");
    let backup = path.with_extension("bak");
    wifi::save(&card.0, DEVICE, "Home", "previous").unwrap();
    let old = fs::read(&path).unwrap();
    wifi::save(&card.0, DEVICE, "Home", "updated-pass").unwrap();
    let new = fs::read(&path).unwrap();
    fs::rename(&path, &draft).unwrap();
    assert!(saved(&card).names().next().is_none());
    fs::write(&path, &old).unwrap();
    assert!(saved(&card).password("Home") == Some("previous"));
    fs::rename(&path, &backup).unwrap();
    assert!(saved(&card).password("Home") == Some("previous"));
    fs::write(&path, &new[..10]).unwrap();
    assert!(saved(&card).password("Home") == Some("previous"));
    wifi::save(&card.0, DEVICE, "Home", "updated-pass").unwrap();
    assert!(fs::read(&path).unwrap() == new);
    assert!(!draft.exists() && !backup.exists());
    fs::write(&backup, &old).unwrap();
    wifi::forget(&card.0, DEVICE, "Home").unwrap();
    assert!(!backup.exists());
    assert!(saved(&card).names().next().is_none());
}

#[test]
fn wrong_device_and_damaged_store_never_fall_back_to_a_legacy_network() {
    let card = Card::new();
    legacy(&card, true, "School", "school-key");
    wifi::forget(&card.0, DEVICE, "School").unwrap();
    let path = path(&card);
    let empty = fs::read(&path).unwrap();
    assert!(wifi::load(&card.0, OTHER).is_err());
    assert!(wifi::save(&card.0, OTHER, "X", "password").is_err());
    assert!(wifi::forget(&card.0, OTHER, "School").is_err());
    assert!(fs::read(&path).unwrap() == empty);
    wifi::save(&card.0, DEVICE, "Test", "new-password").unwrap();
    let mut bytes = fs::read(&path).unwrap();
    for end in 0..bytes.len() {
        fs::write(&path, &bytes[..end]).unwrap();
        assert!(wifi::load(&card.0, DEVICE).is_err());
    }
    bytes[10] ^= 1;
    for damaged in [bytes, std::vec![0; 498]] {
        fs::write(&path, &damaged).unwrap();
        assert!(wifi::load(&card.0, DEVICE).is_err());
        assert!(wifi::save(&card.0, DEVICE, "X", "password").is_err());
        assert!(fs::read(&path).unwrap() == damaged);
    }
}

#[cfg(unix)]
#[test]
fn redirected_staging_cannot_modify_an_unrelated_file() {
    let card = Card::new();
    let other = Card::new();
    let unrelated = other.0.join("unrelated");
    fs::write(&unrelated, b"untouched").unwrap();
    wifi::save(&card.0, DEVICE, "Home", "password").unwrap();
    let draft = path(&card).with_extension("new");
    for link in [false, true] {
        if link {
            std::os::unix::fs::symlink(&unrelated, &draft).unwrap();
        } else {
            fs::hard_link(&unrelated, &draft).unwrap();
        }
        assert!(wifi::forget(&card.0, DEVICE, "Home").is_err());
        assert_eq!(fs::read(&unrelated).unwrap(), b"untouched");
        assert!(saved(&card).password("Home") == Some("password"));
        fs::remove_file(&draft).unwrap();
    }
}
