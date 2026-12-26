use super::*;
use tempfile::TempDir;

const ORIGIN: &str = "https://sync.example.org";
const USER: &str = "reader-雪";
const PASSWORD: &str = "sensitive value\u{2708}";
fn load(dir: &TempDir) -> SessionConfig {
    SessionConfig::load(Some(dir.path().to_owned()))
}

fn logged_in() -> (TempDir, SessionConfig) {
    let dir = tempfile::tempdir().unwrap();
    save_sync_config(dir.path(), ORIGIN, Service::KoSync).unwrap();
    let mut config = load(&dir);
    assert!(!config.automatic_sync());
    assert!(!config.can_remember_login());
    assert!(config.set_automatic_sync(true).is_err());
    config.set_sync_auth(USER.into(), PASSWORD.into()).unwrap();
    assert!(config.can_remember_login());
    (dir, config)
}

#[test]
fn opt_ins_are_independent_and_never_save_login_text_or_catalog_credentials() {
    let (dir, mut config) = logged_in();
    config.opds_auth = Some(("catalog-user".into(), "catalog-password".into()));
    config.set_automatic_sync(true).unwrap();
    assert!(config.automatic_sync());
    assert!(!load(&dir).automatic_sync());
    assert!(load(&dir).sync_auth.is_none());
    config.remember_login().unwrap();
    assert!(!config.automatic_sync());
    let mut restarted = load(&dir);
    assert!(restarted.login_remembered());
    assert!(!restarted.automatic_sync());
    assert!(restarted.opds_auth.is_none());
    assert_eq!(restarted.sync_auth, config.sync_auth);
    restarted.set_automatic_sync(true).unwrap();
    assert!(load(&dir).automatic_sync());
    restarted.set_automatic_sync(false).unwrap();
    assert!(!load(&dir).automatic_sync());
    assert!(load(&dir).login_remembered());

    let files = fs::read_dir(dir.path())
        .unwrap()
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(files.len(), 2);
    for file in files {
        let text = fs::read_to_string(file.path()).unwrap();
        for secret in [USER, PASSWORD, "catalog-user", "catalog-password"] {
            assert!(!text.contains(secret));
        }
    }
    let id = read_slot(&dir.path().join(SLOT_FILE)).unwrap().unwrap();
    restarted.forget_login().unwrap();
    assert_eq!(restarted.sync_auth, config.sync_auth);
    assert!(!restarted.login_remembered());
    assert!(load(&dir).sync_auth.is_none());
    assert!(!dir.path().join(SLOT_FILE).exists());
    assert!(keychain::read(&key(dir.path(), &id), &mut [0; MAX_RECORD]).is_none());
}

#[test]
fn detached_profile_or_changed_endpoint_never_loads_a_login() {
    let (dir, mut config) = logged_in();
    config.remember_login().unwrap();
    config.set_automatic_sync(true).unwrap();

    let other = tempfile::tempdir().unwrap();
    for file in [SLOT_FILE, SYNC_FILE] {
        fs::copy(dir.path().join(file), other.path().join(file)).unwrap();
    }
    assert!(load(&other).sync_auth.is_none());
    assert!(!load(&other).automatic_sync());
    for (origin, service) in [
        ("https://other.example.org", Service::KoSync),
        (ORIGIN, Service::BookOrbit),
    ] {
        save_sync_config(dir.path(), origin, service).unwrap();
        let new = load(&dir);
        assert!(new.sync_auth.is_none());
        assert!(!new.automatic_sync());
        assert!(new.account_warning().is_some());
        assert!(config.set_automatic_sync(true).is_err());
    }
    let mut changed = load(&dir);
    changed
        .set_sync_auth("different".into(), "different-password".into())
        .unwrap();
    assert!(!changed.login_remembered());
    assert!(!changed.automatic_sync());
    save_sync_config(dir.path(), ORIGIN, Service::KoSync).unwrap();
    assert!(load(&dir).sync_auth.is_none());
}

#[test]
fn changing_user_server_or_service_and_signing_out_disconnect_the_old_item() {
    for action in 0..5 {
        let (dir, mut config) = logged_in();
        config.remember_login().unwrap();
        config.set_automatic_sync(true).unwrap();
        match action {
            0 => config
                .set_sync_auth("new-user".into(), "other".into())
                .unwrap(),
            1 => config.set_sync_service(Service::BookOrbit),
            2 => config.set_sync("https://other.example.org".into(), Service::KoSync, true),
            3 => config.sign_out_sync(),
            _ => config.clear_sync(),
        }
        assert!(!config.automatic_sync());
        assert!(!config.login_remembered());
        assert_eq!(config.sync_auth.is_some(), action == 0);
        assert!(!dir.path().join(SLOT_FILE).exists());
        assert!(load(&dir).sync_auth.is_none());
    }
}

#[test]
fn stale_session_cannot_recreate_a_forgotten_item_or_replace_another_user() {
    let (dir, mut first) = logged_in();
    first.remember_login().unwrap();
    let mut second = load(&dir);
    second.sign_out_sync();
    assert!(first.set_automatic_sync(true).is_err());
    second
        .set_sync_auth("different".into(), "new password".into())
        .unwrap();
    second.remember_login().unwrap();
    first.sign_out_sync();
    assert_eq!(load(&dir).sync_auth, second.sync_auth);
}

#[test]
fn unavailable_keychain_fails_closed_and_warns_on_incomplete_sign_out() {
    let (dir, mut config) = logged_in();
    keychain::LOCKED.set(true);
    assert!(config.remember_login().is_err());
    assert!(!dir.path().join(SLOT_FILE).exists());
    keychain::LOCKED.set(false);
    config.remember_login().unwrap();
    config.set_automatic_sync(true).unwrap();
    keychain::LOCKED.set(true);
    let locked = load(&dir);
    assert!(locked.sync_auth.is_none());
    assert!(!locked.automatic_sync());
    assert!(locked.account_warning().is_some());
    config.sign_out_sync();
    assert!(config.account_warning().is_some());
    assert!(!config.automatic_sync());
    assert!(config.sync_auth.is_none());
    keychain::LOCKED.set(false);
    assert!(load(&dir).sync_auth.is_none());
}

#[test]
fn session_only_endpoint_and_foreign_slot_file_are_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = load(&dir);
    config.set_sync(ORIGIN.into(), Service::KoSync, false);
    config.set_sync_auth(USER.into(), PASSWORD.into()).unwrap();
    assert!(!config.can_remember_login());
    assert!(config.remember_login().is_err());
    config.set_automatic_sync(true).unwrap();
    assert!(config.automatic_sync());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

    save_sync_config(dir.path(), ORIGIN, Service::KoSync).unwrap();
    config.set_sync(ORIGIN.into(), Service::KoSync, true);
    let marker = dir.path().join(SLOT_FILE);
    fs::write(&marker, b"unrelated file").unwrap();
    assert!(config.remember_login().is_err());
    assert!(load(&dir).account_warning().is_some());
    config.clear_sync();
    assert_eq!(fs::read(marker).unwrap(), b"unrelated file");
}

#[test]
fn denied_startup_access_allows_manual_use_without_deleting_an_unverified_item() {
    let (dir, mut original) = logged_in();
    original.remember_login().unwrap();
    original.set_automatic_sync(true).unwrap();
    let id = read_slot(&dir.path().join(SLOT_FILE)).unwrap().unwrap();
    keychain::LOCKED.set(true);
    let mut locked = load(&dir);
    keychain::LOCKED.set(false);
    locked
        .set_sync_auth("other".into(), "other-password".into())
        .unwrap();
    assert!(locked.sync_auth.is_some());
    assert!(!locked.automatic_sync());
    assert!(!locked.login_remembered());
    assert!(locked.account_warning().is_some());
    assert!(load(&dir).sync_auth.is_none());
    assert!(keychain::read(&key(dir.path(), &id), &mut [0; MAX_RECORD]).is_some());
}

#[test]
fn failed_persistent_opt_out_also_disables_sync_for_this_session() {
    let (dir, mut config) = logged_in();
    config.remember_login().unwrap();
    config.set_automatic_sync(true).unwrap();
    keychain::LOCKED.set(true);
    assert!(config.set_automatic_sync(false).is_err());
    assert!(!config.automatic_sync());
    assert!(config.account_warning().is_some());
    keychain::LOCKED.set(false);
    assert!(!load(&dir).automatic_sync());
}
