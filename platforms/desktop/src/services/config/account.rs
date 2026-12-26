//! A settings file contains only a random item identifier. Endpoint, profile,
//! login and consent share one Keychain item. Losing the file or changing the
//! endpoint can never turn session credentials into a persistent login.
use super::*;

#[cfg(all(target_os = "macos", not(test)))]
use sinopia_appkit::keychain;
#[cfg(test)]
mod keychain;

#[cfg(all(not(target_os = "macos"), not(test)))]
mod keychain {
    pub fn new_id() -> Option<[u8; 16]> {
        None
    }
    pub fn read(_: &str, _: &mut [u8]) -> Option<usize> {
        None
    }
    pub fn save(_: &str, _: &[u8], _: bool) -> bool {
        false
    }
    pub fn delete(_: &str) -> bool {
        false
    }
}

const SLOT_FILE: &str = "koreader-login-v1";
const MAX_RECORD: usize = 8192;
const UNAVAILABLE: &str = "Could not access the saved KOReader login. Check Keychain Access.";
const REMOVE_FAILED: &str =
    "Could not fully remove the login. Check Sinopia KOReader Sync in Keychain Access.";
const CHANGED: &str = "Sync settings changed. Reopen Sinopia to check your account.";
const SIGN_IN: &str = "Sign in to KOReader Sync first.";

#[derive(Default)]
pub(super) struct Account {
    slot: Option<String>,
    automatic: bool,
    warning: Option<&'static str>,
}

fn read_slot(path: &Path) -> io::Result<Option<String>> {
    let value = read_bounded_file(path, 32)?;
    if let Some(id) = &value
        && (id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(invalid_record());
    }
    Ok(value)
}

fn key(dir: &Path, id: &str) -> String {
    format!("{}-{id}", device_id(Some(dir)))
}

fn valid_login(user: &str, password: &str) -> bool {
    !user.trim().is_empty()
        && user.len() <= 256
        && !password.is_empty()
        && password.len() <= 512
        && !user.chars().chain(password.chars()).any(char::is_control)
}

impl SessionConfig {
    // Include the exact canonical profile bytes in addition to the short
    // device label. Never rely on a hash for authorization.
    fn binding(&self, dir: &Path) -> Option<Vec<u8>> {
        let mut bytes = dir
            .canonicalize()
            .ok()?
            .as_os_str()
            .as_encoded_bytes()
            .to_vec();
        bytes.push(0);
        bytes.extend_from_slice(serialize_mode(self.sync_service).as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(self.sync_origin.as_ref()?.as_bytes());
        bytes.push(0);
        Some(bytes)
    }

    fn read_login(&self, dir: &Path, id: &str) -> Option<(String, String, bool)> {
        let mut data = [0; MAX_RECORD];
        let len = keychain::read(&key(dir, id), &mut data)?;
        let binding = self.binding(dir)?;
        let login = data.get(..len)?.strip_prefix(binding.as_slice())?;
        let mut fields = std::str::from_utf8(login).ok()?.split('\0');
        let (user, password) = (fields.next()?, fields.next()?);
        let automatic = fields.next()?.parse().ok()?;
        (fields.next().is_none() && valid_login(user, password))
            .then(|| (user.to_owned(), password.to_owned(), automatic))
    }

    pub(super) fn load_login(&mut self, dir: &Path) {
        let id = match read_slot(&dir.join(SLOT_FILE)) {
            Ok(Some(id)) => id,
            Ok(None) => return,
            Err(_) => {
                self.account.warning = Some(CHANGED);
                return;
            }
        };
        if let Some((user, password, automatic)) = self.read_login(dir, &id) {
            self.sync_auth = Some((user, password));
            self.account.automatic = automatic;
        } else {
            self.account.warning = Some(UNAVAILABLE);
        }
        self.account.slot = Some(id);
    }

    pub fn account_warning(&self) -> Option<&'static str> {
        self.account.warning
    }

    pub fn login_remembered(&self) -> bool {
        self.account.slot.is_some() && self.sync_auth.is_some()
    }

    pub fn can_remember_login(&self) -> bool {
        cfg!(any(target_os = "macos", test))
            && self.settings_dir.is_some()
            && self.sync_remembered
            && !self.sync_from_legacy
            && self.sync_origin.is_some()
            && self.sync_auth.is_some()
            && self.account.slot.is_none()
    }

    pub fn automatic_sync(&self) -> bool {
        self.account.automatic && self.sync_auth.is_some() && self.sync_origin.is_some()
    }

    /// A fresh sign-in never inherits another account's consent.
    pub fn set_sync_auth(&mut self, user: String, password: String) -> Result<(), &'static str> {
        if !valid_login(&user, &password) || self.sync_origin.is_none() {
            return Err(SIGN_IN);
        }
        let detached = self.forget_login();
        self.sync_auth = None;
        // An inaccessible item must not block manual use once its reference
        // has been removed. Retain the warning until the user saves a login.
        if let Err(error) = detached
            && !self
                .settings_dir()
                .is_some_and(|dir| matches!(read_slot(&dir.join(SLOT_FILE)), Ok(None)))
        {
            return Err(error);
        }
        self.sync_auth = Some((user, password));
        Ok(())
    }

    fn store_login(
        &self,
        dir: &Path,
        id: &str,
        automatic: bool,
        update: bool,
    ) -> Result<(), &'static str> {
        let (user, password) = self.sync_auth.as_ref().ok_or(SIGN_IN)?;
        let saved = load_sync_config(dir).ok().flatten().ok_or(CHANGED)?;
        if self.sync_origin.as_ref() != Some(&saved.origin)
            || self.sync_service != saved.service
            || !valid_login(user, password)
            || read_slot(&dir.join(SLOT_FILE))
                .map_err(|_| CHANGED)?
                .as_deref()
                != self.account.slot.as_deref()
        {
            return Err(CHANGED);
        }
        let mut record = self.binding(dir).ok_or(UNAVAILABLE)?;
        record.extend_from_slice(user.as_bytes());
        record.push(0);
        record.extend_from_slice(password.as_bytes());
        record.extend_from_slice(if automatic { b"\0true" } else { b"\0false" });
        if record.len() > MAX_RECORD || !keychain::save(&key(dir, id), &record, update) {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }

    pub fn remember_login(&mut self) -> Result<(), &'static str> {
        if !self.can_remember_login() {
            return Err("Save the sync server and sign in before saving your login.");
        }
        let dir = self.settings_dir().ok_or(CHANGED)?;
        let id = format!(
            "{:032x}",
            u128::from_be_bytes(keychain::new_id().ok_or(UNAVAILABLE)?)
        );
        // Session-only consent does not become persistent by saving a password.
        self.store_login(dir, &id, false, false)?;
        if write_atomic_record(dir, SLOT_FILE, &id, &id, |path| match read_slot(path)? {
            Some(_) => Err(invalid_record()),
            None => Ok(None),
        })
        .is_err()
        {
            if !keychain::delete(&key(dir, &id)) {
                return Err(REMOVE_FAILED);
            }
            return Err(CHANGED);
        }
        self.account = Account {
            slot: Some(id),
            ..Default::default()
        };
        Ok(())
    }

    pub fn set_automatic_sync(&mut self, enabled: bool) -> Result<(), &'static str> {
        if self.sync_origin.is_none() || self.sync_auth.is_none() {
            return Err(SIGN_IN);
        }
        if let Some(id) = &self.account.slot {
            let dir = self.settings_dir().ok_or(CHANGED)?;
            if let Err(error) = self.store_login(dir, id, enabled, true) {
                // A failed opt-out must not leave automatic sync active locally.
                if !enabled {
                    self.forget_login()?;
                }
                return Err(error);
            }
        }
        self.account.automatic = enabled;
        Ok(())
    }

    /// Disconnect the profile first, even if Keychain deletion is denied.
    /// The current validated login stays available for manual review.
    pub fn forget_login(&mut self) -> Result<(), &'static str> {
        self.account.automatic = false;
        let Some(id) = self.account.slot.take() else {
            return Ok(());
        };
        let dir = self.settings_dir().ok_or(CHANGED)?;
        let marker = dir.join(SLOT_FILE);
        let unlinked = match read_slot(&marker) {
            Ok(Some(current)) if current == id => fs::remove_file(marker).is_ok(),
            Ok(_) => true, // Another session may have saved a different login.
            Err(_) => false,
        };
        // Only a successful login read (or add) verified the item binding.
        // Never delete an item on the authority of a settings file alone.
        if self.sync_auth.is_none() || !keychain::delete(&key(dir, &id)) || !unlinked {
            self.account.warning = Some(REMOVE_FAILED);
            return Err(REMOVE_FAILED);
        }
        self.account.warning = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
