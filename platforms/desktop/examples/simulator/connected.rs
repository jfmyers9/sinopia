//! Connect suspends the filesystem host at input EOF. Only after that host
//! has flushed and dropped can a review replace a save or publish a book.
mod books;
mod catalog;
mod config;
mod menu;
mod panel;
mod preferences;
mod sync;

use super::{Device, Key, invalid, kindle, sd};
use config::{Config, SERVICE};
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
    let mut next: Option<PathBuf> = None;
    loop {
        let mut connect = false;
        let reading = keys
            .by_ref()
            .filter(|key| !matches!(key, Key::Text(_) | Key::Erase))
            .take_while(|key| {
                connect = *key == Key::Connect;
                !connect
            })
            .fuse();
        match (device.is_kindle(), next.as_deref()) {
            (false, None) => sd::run(device, root, display, reading)?,
            (true, None) => kindle::run(device, root, display, reading)?,
            (false, Some(path)) => sd::run_book(device, root, path, display, reading)?,
            (true, Some(path)) => kindle::run_book(device, root, path, display, reading)?,
        }
        if !connect {
            return Ok(());
        }
        let mut menu = Menu::new(device, display, &mut keys)?;
        next = match SERVICE.get() {
            Some(config) => visit(&mut menu, root, device, config)?,
            None => {
                menu.note(
                    "BookOrbit",
                    "Start with --bookorbit and a trusted HTTPS origin.",
                )?;
                None
            }
        };
        if menu.ended() {
            return Ok(());
        }
    }
}

fn visit<D: Display<Error = io::Error>>(
    menu: &mut Menu<D>,
    root: &Path,
    device: Device,
    config: &Config,
) -> io::Result<Option<PathBuf>> {
    while !menu.ended() {
        let options = ["Browse OPDS", "Review KOReader sync", "Return to reader"].map(String::from);
        match menu.pick("BookOrbit", std::slice::from_ref(&config.origin), &options)? {
            Some(0) => {
                if let Some(path) = browse(menu, root, config)? {
                    return Ok(Some(path));
                }
            }
            Some(1) => {
                if let Some(path) = review(menu, root, device, config)? {
                    return Ok(Some(path));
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
    config: &Config,
) -> io::Result<Option<PathBuf>> {
    menu.status("Opening catalog")?;
    let mut browser = match catalog::Browser::open(&config.origin, &config.cancel) {
        Ok(browser) => browser,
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
    config: &Config,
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
    let message = sync::review(
        &config.origin,
        path,
        &root.join("Sinopia"),
        !device.is_kindle(),
        config.map.as_deref(),
        &config.cancel,
        &mut ask,
    )?;
    if !menu.ended() {
        menu.note("KOReader sync", &message)?;
    }
    Ok(Some(path.clone()))
}
