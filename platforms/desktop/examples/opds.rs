use std::{
    env,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    process::ExitCode,
};

use sinopia::networking::{
    Cancellation, Client, Error, Url,
    opds::{BasicAuth, Catalog, CatalogLimits, Page},
};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let (Some(endpoint), Some(library), None) = (args.next(), args.next(), args.next()) else {
        return Err("usage: opds CATALOG_URL LIBRARY_DIRECTORY".into());
    };
    let endpoint = endpoint
        .to_str()
        .and_then(|s| Url::parse(s).ok())
        .ok_or("invalid catalog URL")?;
    let library = PathBuf::from(library);
    let auth = match (
        environment("SINOPIA_OPDS_USER")?,
        environment("SINOPIA_OPDS_PASSWORD")?,
    ) {
        (None, None) => None,
        (Some(user), Some(password)) => Some(BasicAuth::new(&user, &password)?),
        _ => return Err("set both SINOPIA_OPDS_USER and SINOPIA_OPDS_PASSWORD".into()),
    };
    let catalog = Catalog::new(Client::default(), endpoint, auth, CatalogLimits::default())?;
    let cancel = Cancellation::default();
    let signal = cancel.clone();
    ctrlc::set_handler(move || signal.cancel())?;
    let mut page = catalog.start(&cancel)?;
    loop {
        let choices = show(&page);
        let menu = if page.can_search() {
            "Select an item, s to search, r for catalog root, or q to quit: "
        } else {
            "Select an item, r for catalog root, or q to quit: "
        };
        let Some(input) = prompt(menu)? else {
            break;
        };
        match input.as_str() {
            "q" => break,
            "r" => match catalog.start(&cancel) {
                Ok(new_page) => page = new_page,
                Err(error) => report(error)?,
            },
            "s" if page.can_search() => {
                let Some(query) = prompt("Search catalog (blank to go back): ")? else {
                    break;
                };
                if !query.is_empty() {
                    match catalog.search(&page, &query, &cancel) {
                        Ok(new_page) => page = new_page,
                        Err(error) => report(error)?,
                    }
                }
            }
            "s" => report(Error::UnsupportedSearch)?,
            _ => match input
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|n| choices.get(n))
            {
                Some(Choice::Page(url)) => match catalog.page(url, &cancel) {
                    Ok(new_page) => page = new_page,
                    Err(error) => report(error)?,
                },
                Some(Choice::Download(url)) => {
                    let Some(name) = prompt("Save as (.epub, blank to go back): ")? else {
                        break;
                    };
                    if !name.is_empty() {
                        match catalog.import(url, &library, &name, &cancel) {
                            Ok(path) => println!("Imported {}", path.display()),
                            Err(error) => report(error)?,
                        }
                    }
                }
                None => eprintln!("Unknown selection"),
            },
        }
    }
    Ok(())
}

fn environment(name: &str) -> Result<Option<String>, env::VarError> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(error),
    }
}

fn report(error: Error) -> Result<(), Error> {
    if matches!(error, Error::Cancelled) {
        return Err(error);
    }
    eprintln!("{error}");
    Ok(())
}

fn prompt(label: &str) -> io::Result<Option<String>> {
    const MAX_INPUT: u64 = 4096;
    print!("{label}");
    io::stdout().flush()?;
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

fn show(page: &Page) -> Vec<Choice<'_>> {
    println!("\n{}", page.title);
    if page.entries.is_empty() {
        println!("No entries on this page");
    }
    let mut choices = Vec::new();
    for (name, target) in [
        ("Up", &page.up),
        ("Previous page", &page.previous),
        ("Next page", &page.next),
    ] {
        if let Some(url) = target {
            choices.push(Choice::Page(url));
            println!("{}. {name}", choices.len());
        }
    }
    for entry in &page.entries {
        for link in &entry.catalogs {
            choices.push(Choice::Page(&link.url));
            println!("{}. {}", choices.len(), entry.title);
        }
        for link in &entry.epubs {
            choices.push(Choice::Download(&link.url));
            let authors = if entry.authors.is_empty() {
                String::new()
            } else {
                format!(" — {}", entry.authors.join(", "))
            };
            println!(
                "{}. {}{authors} [{}]",
                choices.len(),
                entry.title,
                link.title.as_deref().unwrap_or("EPUB")
            );
        }
    }
    choices
}
