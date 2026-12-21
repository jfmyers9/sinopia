//! Account prompts run on the adapter worker. Rendering a prompt never
//! initiates a request. Only a confirmed sign-in sends the entered pair.
use super::{
    catalog,
    config::{self, Config, Login},
    menu::Menu,
    preferences, sync,
};
use sinopia_core::Display;
use std::{io, path::Path};

#[derive(Clone, Copy)]
pub(super) enum Service {
    Catalog,
    Progress,
}

impl Service {
    fn label(self) -> &'static str {
        match self {
            Self::Catalog => "OPDS",
            Self::Progress => "KOReader",
        }
    }
}

pub(super) fn welcome<D: Display<Error = io::Error>>(
    menu: &mut Menu<D>,
    root: &Path,
    config: &mut Option<Config>,
) -> io::Result<()> {
    let details = [
        "Browse and download EPUBs over OPDS.".into(),
        "Compare KOReader progress with a saved book.".into(),
        "Or keep reading offline.".into(),
    ];
    let choices = ["Set up BookOrbit", "Read offline"].map(String::from);
    if menu.pick("BookOrbit", &details, &choices)? == Some(0) && server(menu, root, config)? {
        settings(menu, root, config)?;
    }
    Ok(())
}

fn server<D: Display<Error = io::Error>>(
    menu: &mut Menu<D>,
    root: &Path,
    config: &mut Option<Config>,
) -> io::Result<bool> {
    // Fit the entire address on the smallest trust and sign-in panels.
    let mut previous = String::new();
    while !menu.ended() {
        let Some(input) = menu.edit("Server (https://host)", &previous, false, 160)? else {
            break;
        };
        let Ok(origin) = config::origin(input.trim()) else {
            previous = input;
            menu.note(
                "Check server address",
                "Enter https://books.example.org without a path or login.",
            )?;
            continue;
        };
        let rows = ["Use for this session", "Remember server", "Cancel"].map(String::from);
        let mut details = address(&origin);
        details.push("Passwords stay in memory until sign-out or quit.".into());
        if config.is_some() {
            details.push("Changing server signs out both accounts.".into());
        }
        let remember = match menu.pick("Trust this server?", &details, &rows)? {
            Some(0) => false,
            Some(1) => true,
            _ => break,
        };
        // A session override must leave any previously saved server alone.
        if remember && preferences::save(root, &origin).is_err() {
            menu.note(
                "Server unchanged",
                "Cannot update the saved address on this card.",
            )?;
            break;
        }
        *config = Some(Config::new(origin, remember));
        return Ok(true);
    }
    Ok(false)
}

// Preserve host suffixes when a wide hostname would be ellipsized.
pub(super) fn address(origin: &str) -> Vec<String> {
    if origin.len() <= 36 {
        // Leave ordinary addresses together. The panel can wrap a second line.
        return vec![origin.to_owned()];
    }
    origin
        .as_bytes()
        .chunks(20)
        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
        .collect()
}

pub(super) fn settings<D: Display<Error = io::Error>>(
    menu: &mut Menu<D>,
    root: &Path,
    config: &mut Option<Config>,
) -> io::Result<()> {
    while !menu.ended() {
        let Some(current) = config.as_mut() else {
            break;
        };
        let mut details = address(&current.origin);
        details.push(
            if current.remembered {
                "Server saved on this card."
            } else {
                "Server for this session."
            }
            .into(),
        );
        details.push("Use separate logins for books and progress.".into());
        let mut choices = vec![
            format!("OPDS · {}", current.opds.action()),
            format!("KOReader · {}", current.sync.action()),
            "Test catalog".into(),
            "Change server".into(),
            "Sign out".into(),
            "Forget server".into(),
        ];
        if !current.remembered {
            choices.push("Remember server".into());
        }
        choices.push("Done · Browse or review".into());
        match menu.pick("BookOrbit settings", &details, &choices)? {
            Some(0) => {
                sign_in(menu, current, Service::Catalog)?;
            }
            Some(1) => {
                sign_in(menu, current, Service::Progress)?;
            }
            Some(2) => {
                menu.status("Testing catalog")?;
                match current.catalog() {
                    Ok(_) => menu.note("Catalog available", "Browse OPDS to find a book.")?,
                    Err(error) => menu.note("Catalog unavailable", &error.to_string())?,
                }
            }
            Some(3) => {
                server(menu, root, config)?;
            }
            Some(4) => {
                if menu.confirm(
                    "Sign out?",
                    "Clear both session logins and keep the server address.",
                    "Sign out",
                )? {
                    current.sign_out();
                }
            }
            Some(5) => {
                if menu.confirm("Forget BookOrbit?", "Remove the saved address and both logins. Books and progress stay on the card.", "Forget server")? {
                    current.sign_out();
                    if preferences::forget(root).is_err() {
                        menu.note("Signed out","Could not remove the saved address.")?;
                    } else {
                        *config = None;
                        break;
                    }
                }
            }
            Some(6) if !current.remembered => {
                if menu.confirm(
                    "Remember server?",
                    "Save this address on the card, replacing any previous server. Logins stay in memory.",
                    "Remember server",
                )? {
                    if preferences::save(root, &current.origin).is_ok() {
                        current.remembered = true;
                    } else {
                        menu.note("Server unchanged", "Cannot save the address on this card.")?;
                    }
                }
            }
            _ => break,
        }
    }
    Ok(())
}

pub(super) fn sign_in<D: Display<Error = io::Error>>(
    menu: &mut Menu<D>,
    config: &mut Config,
    service: Service,
) -> io::Result<bool> {
    let name = service.label();
    if config.origin.len() > 160 {
        menu.note(
            "Address too long",
            "Use a shorter server address so you can verify it in full.",
        )?;
        return Ok(false);
    }
    let Some(user) = menu.edit(&format!("{name} username"), "", false, 256)? else {
        return Ok(false);
    };
    if user.trim().is_empty() {
        menu.note("Username required", "Enter the username for this service.")?;
        return Ok(false);
    }
    let Some(password) = menu.edit(&format!("{name} password"), "", true, 512)? else {
        return Ok(false);
    };
    if password.is_empty() {
        menu.note("Password required", "Enter the password for this service.")?;
        return Ok(false);
    }
    let mut details = address(&config.origin);
    details.push("Only sign in to a server you trust. Passwords are not saved.".into());
    let options = ["Cancel", "Test and sign in"].map(String::from);
    if menu.pick(&format!("{name} sign-in"), &details, &options)? != Some(1) {
        return Ok(false);
    }
    menu.status("Signing in")?;
    let credentials = (user.as_str(), password.as_str());
    let result = match service {
        Service::Catalog => {
            catalog::Browser::connect(&config.origin, Some(credentials), &config.cancel).map(drop)
        }
        Service::Progress => sync::check(&config.origin, credentials, &config.cancel),
    };
    if let Err(error) = result {
        menu.note(&format!("{name} sign-in failed"), &error.to_string())?;
        return Ok(false);
    }
    let login = Login::Session(user, password);
    match service {
        Service::Catalog => config.opds = login,
        Service::Progress => config.sync = login,
    }
    menu.note(&format!("{name} connected"), "Signed in for this session.")?;
    Ok(true)
}
