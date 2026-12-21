//! Connect suspends the filesystem host at input EOF. Only after that host
//! has flushed and dropped can a review replace a save or publish a book.
mod automatic;
mod books;
mod catalog;
mod config;
#[cfg(test)]
mod lifecycle;
mod menu;
mod panel;
mod preferences;
mod setup;
mod sync;

use super::{Device, Key, invalid, kindle, sd};
use automatic::Reading;
use config::{Config, Login};
pub use config::{cancel, configure};
use menu::Menu;
use sinopia_core::Display;
use std::{
    io,
    path::{Path, PathBuf},
};

pub fn run(
    device: Device,
    root: &Path,
    display: &mut impl Display<Error = io::Error>,
    mut keys: impl Iterator<Item = Key>,
) -> io::Result<()> {
    let loaded = Config::load(root);
    let mut unreadable = loaded.is_err();
    let mut service = loaded.unwrap_or_default();
    let mut next = None;
    while read_until_connect(device, root, display, &mut keys, next.take())? {
        let mut menu = Menu::new(device, display, &mut keys)?;
        if unreadable {
            menu.note(
                "Settings unavailable",
                "Cannot read the saved address. You can still set up a session.",
            )?;
            unreadable = false;
        }
        if !menu.ended() {
            next = visit(&mut menu, root, device, &mut service)?;
        }
        if menu.ended() {
            return Ok(());
        }
    }
    Ok(())
}

fn read_until_connect(
    device: Device,
    root: &Path,
    display: &mut impl Display<Error = io::Error>,
    keys: &mut impl Iterator<Item = Key>,
    next: Option<Reading>,
) -> io::Result<bool> {
    let mut connect = false;
    // Connect is intercepted before the reader receives a key. Don't let
    // this host shortcut close a suspended X4 Pro or start any requests.
    let mut sleeping = false;
    let reading = keys
        .by_ref()
        .filter(|key| {
            match key {
                Key::Sleep => sleeping = true,
                Key::Wake => sleeping = false,
                Key::Connect if sleeping => return false,
                Key::Text(_) | Key::Erase => return false,
                _ => {}
            }
            true
        })
        .take_while(|key| {
            connect = *key == Key::Connect;
            !connect
        })
        .fuse();
    if let Some(mut book) = next {
        book.read(device, root, display, reading)?;
        if !book.finish(device, display, keys, connect)? {
            return Ok(false);
        }
    } else if device.is_kindle() {
        kindle::run(device, root, display, reading)?;
    } else {
        sd::run(device, root, display, reading)?;
    }
    Ok(connect)
}

fn visit<D: Display<Error = io::Error>>(
    menu: &mut Menu<D>,
    root: &Path,
    device: Device,
    service: &mut Option<Config>,
) -> io::Result<Option<Reading>> {
    while !menu.ended() {
        let Some(config) = service else {
            setup::welcome(menu, root, service)?;
            if service.is_none() {
                break;
            }
            continue;
        };
        let options = [
            "Browse OPDS",
            "Review KOReader sync",
            "Account settings",
            "Read with sync",
            "Return to reader",
        ]
        .map(String::from);
        let mut details = setup::address(&config.origin);
        details.push(format!("OPDS · {}", config.opds.status()));
        details.push(format!("KOReader · {}", config.sync.status()));
        match menu.pick("BookOrbit", &details, &options)? {
            Some(0) => {
                if let Some(path) = browse(menu, root, config)? {
                    return Ok(Some(Reading::local(path)));
                }
            }
            Some(1) => {
                if let Some(path) = review(menu, root, device, config)? {
                    return Ok(Some(Reading::local(path)));
                }
            }
            Some(2) => setup::settings(menu, root, service)?,
            Some(3) => {
                if let Some(book) = automatic::choose(menu, root, device, config)? {
                    return Ok(Some(book));
                }
            }
            _ => break,
        }
    }
    Ok(None)
}

fn browse<D: Display<Error = io::Error>>(
    menu: &mut Menu<D>,
    root: &Path,
    config: &mut Config,
) -> io::Result<Option<PathBuf>> {
    menu.status("Opening catalog")?;
    let mut browser = match config.catalog() {
        Ok(browser) => browser,
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            let options = ["Sign in to OPDS", "Back"].map(String::from);
            if menu.pick(
                "Sign-in required",
                &["Use your BookOrbit OPDS credentials.".into()],
                &options,
            )? != Some(0)
                || !setup::sign_in(menu, config, setup::Service::Catalog)?
            {
                return Ok(None);
            }
            menu.status("Opening catalog")?;
            match config.catalog() {
                Ok(browser) => browser,
                Err(error) => {
                    menu.note("Catalog unavailable", &error.to_string())?;
                    return Ok(None);
                }
            }
        }
        Err(error) => {
            menu.note("Catalog unavailable", &error.to_string())?;
            return Ok(None);
        }
    };
    while !menu.ended() {
        let mut items = browser.items();
        let end = items.len();
        if browser.can_search() {
            items.push("Search catalog".into());
        }
        items.push("Back to BookOrbit".into());
        let Some(index) = menu.pick(browser.title(), &[], &items)? else {
            break;
        };
        if index == end && browser.can_search() {
            if let Some(query) = menu.query()? {
                menu.status("Searching catalog")?;
                if let Err(error) = browser.search(&query, &config.cancel) {
                    menu.note("Search failed", &error.to_string())?;
                }
            }
            continue;
        }
        if index >= end {
            break;
        }
        if browser.is_download(index) {
            if !menu.confirm("Download EPUB?", &items[index], "Download and open")? {
                continue;
            }
            menu.status("Checking download")?;
        } else {
            menu.status("Opening catalog page")?;
        }
        match browser.choose(index, &root.join("Books"), &config.cancel) {
            Ok(Some(path)) => return Ok(Some(path)),
            Ok(None) => (),
            Err(error) => menu.note("Catalog error", &error.to_string())?,
        }
    }
    Ok(None)
}

fn review<D: Display<Error = io::Error>>(
    menu: &mut Menu<D>,
    root: &Path,
    device: Device,
    config: &mut Config,
) -> io::Result<Option<PathBuf>> {
    menu.status("Checking saved books")?;
    let books = match books::saved(root) {
        Ok(books) if books.is_empty() => {
            menu.note("No saved progress", "Open a book and turn a page first.")?;
            return Ok(None);
        }
        Ok(books) => books,
        Err(error) => {
            menu.note("Cannot list saves", &error.to_string())?;
            return Ok(None);
        }
    };
    let names: Vec<_> = books.iter().map(|(name, _)| name.clone()).collect();
    let Some(i) = menu.pick("Review saved book", &[], &names)? else {
        return Ok(None);
    };
    let (name, path) = &books[i];
    if matches!(config.sync, Login::SignedOut) {
        let choices = ["Sign in to KOReader", "Back"].map(String::from);
        if menu.pick(
            "Sign-in required",
            &["Use your progress account, separate from OPDS.".into()],
            &choices,
        )? != Some(0)
            || !setup::sign_in(menu, config, setup::Service::Progress)?
        {
            return Ok(None);
        }
    }
    menu.status("Comparing progress")?;
    let mut ask = |details: &[String], options: &[&str]| {
        let labels: Vec<_> = options.iter().copied().map(String::from).collect();
        let choice = menu.pick("KOReader sync", details, &labels)?.unwrap_or(0);
        if choice != 0 && menu.confirm("Confirm change", name, options[choice])? {
            menu.status("Checking progress")?;
            return Ok(choice);
        }
        Ok(0)
    };
    let message = if let Some(credentials) = config.sync.pair() {
        sync::review_account(
            &config.origin,
            path,
            &root.join("Sinopia"),
            !device.is_kindle(),
            config.map.as_deref(),
            &config.cancel,
            credentials,
            &mut ask,
        )?
    } else if matches!(config.sync, Login::FromLaunch) {
        sync::review(
            &config.origin,
            path,
            &root.join("Sinopia"),
            !device.is_kindle(),
            config.map.as_deref(),
            &config.cancel,
            &mut ask,
        )?
    } else {
        return Ok(None);
    };
    if !menu.ended() {
        menu.note("KOReader sync", &message)?;
    }
    Ok(Some(path.clone()))
}
