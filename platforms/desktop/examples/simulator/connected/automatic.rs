//! Opt in for exactly one selected publication. Returning to the shelf ends
//! the session, even if the next selection has the same local book ID.
#[cfg(test)]
mod tests;
use super::{
    Config, Device, Key, Login, Menu, books, kindle, sd, setup,
    sync::session::automatic::{self, Account},
};
use sinopia::networking::Cancellation;
use sinopia_core::Display;
use std::{
    env, io,
    path::{Path, PathBuf},
};

type Close = Box<dyn FnOnce(Cancellation) -> Result<String, String>>;

pub(super) struct Reading {
    path: PathBuf,
    close: Option<Close>,
}

// Launch credentials apply only to the explicit launch origin. In particular,
// a remembered server and a signed-out account must never consult the shell.
fn credentials(
    login: &Login,
    state: &Path,
    var: impl Fn(&str) -> Option<String>,
) -> Option<(String, String, String)> {
    let card_id = || super::sync::card_id(state);
    match login {
        Login::Session(user, password) => Some((user.clone(), password.clone(), card_id())),
        Login::FromLaunch => Some((
            var("SINOPIA_SYNC_USER")?,
            var("SINOPIA_SYNC_PASSWORD")?,
            var("SINOPIA_SYNC_DEVICE_ID")
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(card_id),
        )),
        Login::SignedOut => None,
    }
}

pub(super) fn choose<D: Display<Error = io::Error>>(
    menu: &mut Menu<D>,
    root: &Path,
    device: Device,
    config: &mut Config,
) -> io::Result<Option<Reading>> {
    menu.status("Checking books")?;
    let books = match books::available(root) {
        Ok(books) if books.is_empty() => {
            menu.note("No books", "Download or add an EPUB first.")?;
            return Ok(None);
        }
        Ok(books) => books,
        Err(error) => {
            menu.note("Cannot list books", &error.to_string())?;
            return Ok(None);
        }
    };
    let (titles, paths): (Vec<_>, Vec<_>) = books.into_iter().unzip();
    let details = [
        "Receive KOReader progress when opening.".into(),
        "Send changes when leaving this book.".into(),
    ];
    let Some(index) = menu.pick("Read with sync", &details, &titles)? else {
        return Ok(None);
    };
    let path = paths
        .into_iter()
        .nth(index)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let state = root.join("Sinopia");
    let mut pair = credentials(&config.sync, &state, |key| env::var(key).ok());
    if pair.is_none() {
        if !setup::sign_in(menu, config, setup::Service::Progress)? || menu.ended() {
            return Ok(None);
        }
        pair = credentials(&config.sync, &state, |_| None);
    }
    let Some((user, password, device_id)) = pair else {
        return Ok(None);
    };
    let origin = config.origin.clone();
    let account = Account {
        origin: &origin,
        user: &user,
        password: &password,
        device: &device_id,
    };
    menu.status("Checking progress")?;
    let result = automatic::open(
        &account,
        &path,
        &state,
        !device.is_kindle(),
        config.cancel.clone(),
    );
    let (session, message) = match result {
        Ok(opened) => opened,
        Err(message) => {
            let options = ["Read offline", "Back"].map(String::from);
            let details = [message, "Use Review KOReader sync to compare saves.".into()];
            return Ok(
                (menu.pick("Sync unavailable", &details, &options)? == Some(0))
                    .then(|| Reading::local(path)),
            );
        }
    };
    if menu.pick("Read with sync", &[message], &["Continue".into()])? != Some(0) {
        return Ok(None);
    }
    // Capture the authorized account and session together. A later sign-in,
    // server change or book selection cannot redirect this close.
    let close = move |cancel| {
        let account = Account {
            origin: &origin,
            user: &user,
            password: &password,
            device: &device_id,
        };
        automatic::close(session, &account, cancel)
    };
    Ok(Some(Reading {
        path,
        close: Some(Box::new(close)),
    }))
}

impl Reading {
    pub(super) fn local(path: PathBuf) -> Self {
        Self { path, close: None }
    }

    pub(super) fn read<D: Display<Error = io::Error>>(
        &mut self,
        device: Device,
        root: &Path,
        display: &mut D,
        keys: impl Iterator<Item = Key>,
    ) -> io::Result<()> {
        if self.close.is_none() {
            return if device.is_kindle() {
                kindle::run_book(device, root, &self.path, display, keys)
            } else {
                sd::run_book(device, root, &self.path, display, keys)
            };
        }
        let mut shelf = |display: &mut D, keys: &mut dyn Iterator<Item = Key>| {
            finish(&mut self.close, device, display, keys, true)
        };
        if device.is_kindle() {
            kindle::read_book(device, root, &self.path, display, keys, &mut shelf)
        } else {
            sd::read_book(device, root, &self.path, display, keys, Some(&mut shelf))
        }
    }

    pub(super) fn finish<D: Display<Error = io::Error>>(
        mut self,
        device: Device,
        display: &mut D,
        keys: &mut dyn Iterator<Item = Key>,
        connect: bool,
    ) -> io::Result<bool> {
        finish(&mut self.close, device, display, keys, connect)
    }
}

// The first acknowledged return to the shelf, Connect, or clean reader EOF
// consumes the session. Display and storage errors skip this path entirely.
fn finish<D: Display<Error = io::Error>>(
    pending: &mut Option<Close>,
    device: Device,
    display: &mut D,
    keys: &mut dyn Iterator<Item = Key>,
    interactive: bool,
) -> io::Result<bool> {
    let Some(close) = pending.take() else {
        return Ok(true);
    };
    // Window shutdown cancels the shared foreground token before sending EOF.
    // A clean final send needs its own bounded transaction in that case.
    let (title, message) = match close(Cancellation::default()) {
        Ok(message) => ("BookOrbit sync", message),
        Err(error) => (
            "Sync incomplete",
            format!("{error} Use Review KOReader sync to compare saves."),
        ),
    };
    if !interactive {
        eprintln!("{title}: {message}");
        return Ok(false);
    }
    let mut menu = Menu::new(device, display, keys)?;
    menu.note(title, &message)?;
    Ok(!menu.ended())
}
