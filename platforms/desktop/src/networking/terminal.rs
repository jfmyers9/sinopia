use std::{
    env,
    io::{self, BufRead, Read, Write},
    path::Path,
};

use super::{
    Cancellation, Client, Error, Url,
    opds::{BasicAuth, Catalog, CatalogLimits, ImportTarget, Page},
};

/// Browse a catalog on standard input and output. Imports go into the
/// supplied directory. The command returns on quit or end of input.
pub fn run_opds(endpoint: &str, library: &Path) -> Result<(), Box<dyn std::error::Error>> {
    run_opds_with_cancel(endpoint, library, &Cancellation::default())
}

/// Use a caller-owned cancellation token for transfers. The host owns
/// signal handling. A pending terminal read still needs input or EOF.
pub fn run_opds_with_cancel(
    endpoint: &str,
    library: &Path,
    cancel: &Cancellation,
) -> Result<(), Box<dyn std::error::Error>> {
    browse(endpoint, library, cancel, ImportTarget::Desktop)
}

/// Stage downloads in a local directory using the embedded reader checks.
/// This does not read device state, copy to hardware or start a session.
pub fn run_device_opds_with_cancel(
    endpoint: &str,
    library: &Path,
    cancel: &Cancellation,
) -> Result<(), Box<dyn std::error::Error>> {
    browse(endpoint, library, cancel, ImportTarget::Device)
}

fn browse(
    endpoint: &str,
    library: &Path,
    cancel: &Cancellation,
    target: ImportTarget,
) -> Result<(), Box<dyn std::error::Error>> {
    cancel.check()?;
    if endpoint.len() > super::MAX_URL {
        return Err(Error::InvalidUrl.into());
    }
    let endpoint = Url::parse(endpoint).map_err(|_| Error::InvalidUrl)?;
    let auth = match (
        environment("SINOPIA_OPDS_USER")?,
        environment("SINOPIA_OPDS_PASSWORD")?,
    ) {
        (None, None) => None,
        (Some(user), Some(password)) => Some(BasicAuth::new(&user, &password)?),
        _ => return Err("set both SINOPIA_OPDS_USER and SINOPIA_OPDS_PASSWORD".into()),
    };
    let catalog = Catalog::new(Client::default(), endpoint, auth, CatalogLimits::default())?;
    let mut page = catalog.start(cancel)?;
    let mut output = io::stdout();
    if matches!(target, ImportTarget::Device) {
        writeln!(
            output,
            "Device import checks the first page in Sans and Serif, then paginates the book in Serif."
        )?;
    }
    loop {
        let choices = show(&page, &mut output)?;
        let menu = if page.can_search() {
            "Select an item, s to search, r for catalog root, or q to quit: "
        } else {
            "Select an item, r for catalog root, or q to quit: "
        };
        let Some(input) = prompt(menu, &mut output)? else {
            break;
        };
        let next = match input.as_str() {
            "q" => break,
            "r" => catalog.start(cancel),
            "s" if page.can_search() => {
                let Some(query) = prompt("Search catalog (blank to go back): ", &mut output)?
                else {
                    break;
                };
                if query.is_empty() {
                    continue;
                }
                catalog.search(&page, &query, cancel)
            }
            "s" => Err(Error::UnsupportedSearch),
            _ => match input
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|n| choices.get(n))
            {
                Some(Choice::Page(url)) => catalog.page(url, cancel),
                Some(Choice::Download(url)) => {
                    let Some(name) = prompt("Save as (.epub, blank to go back): ", &mut output)?
                    else {
                        break;
                    };
                    if !name.is_empty() {
                        match catalog.import_for(target, url, library, &name, cancel) {
                            Ok(path) => writeln!(output, "Imported {}", path.display())?,
                            Err(error) => report(error)?,
                        }
                    }
                    continue;
                }
                None => {
                    writeln!(io::stderr(), "Unknown selection")?;
                    continue;
                }
            },
        };
        match next {
            Ok(new_page) => page = new_page,
            Err(error) => report(error)?,
        }
    }
    Ok(())
}

fn environment(name: &str) -> Result<Option<String>, Error> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(Error::InvalidCredentials),
    }
}

fn report(error: Error) -> Result<(), Error> {
    if matches!(error, Error::Cancelled) {
        return Err(error);
    }
    writeln!(io::stderr(), "{error}")?;
    Ok(())
}

fn prompt(label: &str, output: &mut impl Write) -> io::Result<Option<String>> {
    const MAX_INPUT: u64 = 4096;
    write!(output, "{label}")?;
    output.flush()?;
    let mut input = String::new();
    let size = io::stdin()
        .lock()
        .take(MAX_INPUT + 1)
        .read_line(&mut input)?;
    if size as u64 > MAX_INPUT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "input is too long",
        ));
    }
    Ok((size != 0).then(|| input.trim().to_owned()))
}

enum Choice<'a> {
    Page(&'a Url),
    Download(&'a Url),
}

fn show<'a>(page: &'a Page, output: &mut impl Write) -> io::Result<Vec<Choice<'a>>> {
    writeln!(output, "\n{}", page.title)?;
    if page.entries.is_empty() {
        writeln!(output, "No entries on this page")?;
    }
    let mut choices = Vec::new();
    for (name, target) in [
        ("Up", &page.up),
        ("Previous page", &page.previous),
        ("Next page", &page.next),
    ] {
        if let Some(url) = target {
            choices.push(Choice::Page(url));
            writeln!(output, "{}. {name}", choices.len())?;
        }
    }
    for entry in &page.entries {
        for link in &entry.catalogs {
            choices.push(Choice::Page(&link.url));
            writeln!(output, "{}. {}", choices.len(), entry.title)?;
        }
        for link in &entry.epubs {
            choices.push(Choice::Download(&link.url));
            write!(output, "{}. {}", choices.len(), entry.title)?;
            for (index, author) in entry.authors.iter().enumerate() {
                let separator = if index == 0 { " — " } else { ", " };
                write!(output, "{separator}{author}")?;
            }
            writeln!(output, " [{}]", link.title.as_deref().unwrap_or("EPUB"))?;
        }
    }
    Ok(choices)
}
