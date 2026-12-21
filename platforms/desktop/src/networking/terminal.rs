use std::{
    env,
    io::{self, BufRead, Read, Write},
    path::Path,
};

use sinopia_reader::opds::{MAX_QUERY_BYTES, SearchTerms};
use sinopia_storage::library::search;

use super::{
    Cancellation, Client, Error, Url,
    opds::{BasicAuth, Catalog, CatalogLimits, Entry, ImportTarget, Page},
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
    run_catalog(endpoint, library, cancel, ImportTarget::Desktop, false)
}

/// Stage downloads in a local directory using the embedded reader checks.
/// This does not read device state, copy to hardware or start a session.
pub fn run_device_opds_with_cancel(
    endpoint: &str,
    library: &Path,
    cancel: &Cancellation,
) -> Result<(), Box<dyn std::error::Error>> {
    run_catalog(endpoint, library, cancel, ImportTarget::Device, false)
}

/// Select the origin policy before reading credentials or requesting any feed.
pub fn run_catalog(
    endpoint: &str,
    library: &Path,
    cancel: &Cancellation,
    target: ImportTarget,
    tailscale: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    cancel.check()?;
    if endpoint.len() > super::MAX_URL {
        return Err(Error::InvalidUrl.into());
    }
    let (endpoint, client) = if tailscale {
        let hint = "expected a Tailscale HTTPS catalog URL on machine.tailnet.ts.net";
        let url = tailnet_url(endpoint).ok_or(hint)?;
        let client = Client::tailscale(&url).map_err(|_| hint)?;
        (url, client)
    } else {
        (
            Url::parse(endpoint).map_err(|_| Error::InvalidUrl)?,
            Client::default(),
        )
    };
    let auth = match (
        environment("SINOPIA_OPDS_USER")?,
        environment("SINOPIA_OPDS_PASSWORD")?,
    ) {
        (None, None) => None,
        (Some(user), Some(password)) => Some(BasicAuth::new(&user, &password)?),
        _ => return Err("set both SINOPIA_OPDS_USER and SINOPIA_OPDS_PASSWORD".into()),
    };
    let catalog = Catalog::new(client, endpoint, auth, CatalogLimits::default())?;
    let mut page = catalog.start(cancel)?;
    let mut filter = String::new();
    let mut output = io::stdout();
    if matches!(target, ImportTarget::Device) {
        writeln!(
            output,
            "Device import checks the first page in Sans and Serif, then paginates the book in Serif."
        )?;
    }
    loop {
        let choices = show(&page, &filter, cancel, &mut output)?;
        let menu = if page.can_search() {
            "Select an item, f to filter this page, s to search the catalog, r for root, or q to quit: "
        } else {
            "Select an item, f to filter this page, r for root, or q to quit: "
        };
        let Some(input) = prompt(menu, &mut output)? else {
            break;
        };
        cancel.check()?;
        let next = match input.as_str() {
            "q" => break,
            "r" => catalog.start(cancel),
            "f" => {
                let Some(query) =
                    prompt("Filter by title or author (blank to clear): ", &mut output)?
                else {
                    break;
                };
                if !query.is_empty() && SearchTerms::new(&query).is_err() {
                    writeln!(
                        io::stderr(),
                        "Use at most {MAX_QUERY_BYTES} UTF-8 bytes without control characters"
                    )?;
                } else {
                    filter = query;
                }
                continue;
            }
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
                None | Some(Choice::Hidden) => {
                    writeln!(io::stderr(), "Unknown selection")?;
                    continue;
                }
            },
        };
        match next {
            Ok(new_page) => {
                page = new_page;
                filter.clear();
            }
            Err(error) => report(error)?,
        }
    }
    Ok(())
}

// Check the original authority before URL normalization can erase empty
// credentials, backslashes, percent escapes or extra leading slashes.
// Client::tailscale checks the normalized hostname and every subsequent URL.
fn tailnet_url(raw: &str) -> Option<Url> {
    let (scheme, rest) = raw.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if !scheme.eq_ignore_ascii_case("https")
        || authority.is_empty()
        || !authority.is_ascii()
        || authority.contains(['@', '%'])
        || authority.ends_with(':')
        || raw.contains(['\\', '#'])
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    Url::parse(raw).ok()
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
    Hidden,
}

// A term may match any contributor. OPDS entries have no local filename,
// and acquisition URLs can contain private tokens.
fn matches_filter(entry: &Entry, filter: &str) -> bool {
    filter.split_whitespace().all(|term| {
        search::matches(term, &entry.title, "", "")
            || entry
                .authors
                .iter()
                .any(|author| search::matches(term, "", author, ""))
    })
}

fn show<'a>(
    page: &'a Page,
    filter: &str,
    cancel: &Cancellation,
    output: &mut impl Write,
) -> Result<Vec<Choice<'a>>, Error> {
    cancel.check()?;
    writeln!(output, "\n{}", page.title)?;
    if !filter.is_empty() {
        writeln!(output, "Page filter: {filter} (f then blank to clear)")?;
    }
    let mut choices = Vec::new();
    let links: usize = page
        .entries
        .iter()
        .map(|entry| entry.catalogs.len() + entry.epubs.len())
        .sum();
    choices
        .try_reserve_exact(3 + links)
        .map_err(|_| Error::TooLarge)?;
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
    let mut has_entries = false;
    for entry in &page.entries {
        cancel.check()?;
        if !matches_filter(entry, filter) {
            // Preserve every original number, but never store a selectable
            // URL for a hidden catalog or edition.
            choices.resize_with(
                choices.len() + entry.catalogs.len() + entry.epubs.len(),
                || Choice::Hidden,
            );
            continue;
        }
        has_entries |= !entry.catalogs.is_empty() || !entry.epubs.is_empty();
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
    if !has_entries {
        if filter.is_empty() {
            writeln!(output, "No entries on this page")?;
        } else {
            writeln!(output, "No matching entries on this page")?;
        }
    }
    cancel.check()?;
    Ok(choices)
}
