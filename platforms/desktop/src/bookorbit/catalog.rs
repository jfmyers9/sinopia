//! OPDS catalog browsing, search, and Desktop EPUB import for BookOrbit.

use super::config::opds_endpoint;
use sinopia::networking::{
    Cancellation, Client, Error, Url,
    opds::{BasicAuth, Catalog, CatalogLimits, Entry, ImportTarget, Page},
};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

const MAX_HISTORY: usize = 16;

/// One active OPDS browsing session with page history for Back and Home.
pub struct CatalogSession {
    catalog: Catalog,
    start: Url,
    page: Page,
    history: Vec<Page>,
}

/// Interactive row in the OPDS catalog browser.
#[derive(Clone)]
pub enum CatalogItem {
    Search,
    Download {
        label: String,
        title: String,
        author: String,
        url: Url,
    },
    Subsection {
        label: String,
        url: Url,
    },
    NextPage(Url),
    PreviousPage(Url),
    Up(Url),
    Back,
    Home,
}

impl CatalogItem {
    pub fn label(&self) -> String {
        match self {
            Self::Search => "Search catalog…".into(),
            Self::Download { label, .. } => label.clone(),
            Self::Subsection { label, .. } => format!("▸ {label}"),
            Self::NextPage(_) => "Next page".into(),
            Self::PreviousPage(_) => "Previous page".into(),
            Self::Up(_) => "Up".into(),
            Self::Back => "Back".into(),
            Self::Home => "Home".into(),
        }
    }
}

fn redacted_error(error: Error) -> String {
    match error {
        Error::Cancelled => "Cancelled.".into(),
        Error::InvalidCredentials => "Enter a valid OPDS username and password.".into(),
        Error::AccessDenied(status) if status.as_u16() == 401 => {
            "Sign in or check your OPDS username and password.".into()
        }
        Error::AccessDenied(_) => "Check your account's OPDS access.".into(),
        Error::Status(status) if status.is_server_error() => {
            "BookOrbit is unavailable. Try again later.".into()
        }
        Error::InvalidFeed | Error::Status(_) => {
            "Check the BookOrbit server and OPDS settings.".into()
        }
        Error::Unavailable | Error::Http => {
            "Check the server address and network connection.".into()
        }
        Error::Tls => "Check the server's HTTPS certificate.".into(),
        Error::Timeout => "Connection timed out. Try again.".into(),
        other => other.to_string(),
    }
}

impl CatalogSession {
    /// Read-only OPDS root fetch. `None` always means anonymous access.
    pub fn connect(
        origin: &str,
        credentials: Option<(&str, &str)>,
        cancel: &Cancellation,
    ) -> Result<Self, String> {
        let start = opds_endpoint(origin).ok_or_else(|| {
            "Use an HTTPS server without a path, or HTTP loopback with a port.".to_owned()
        })?;
        cancel.check().map_err(redacted_error)?;
        let auth = credentials
            .map(|(user, password)| BasicAuth::new(user, password))
            .transpose()
            .map_err(redacted_error)?;
        let client = Client::same_origin(&start).map_err(redacted_error)?;
        let catalog = Catalog::new(client, start.clone(), auth, CatalogLimits::default())
            .map_err(redacted_error)?;
        let page = catalog.start(cancel).map_err(redacted_error)?;
        Ok(Self {
            catalog,
            start,
            page,
            history: Vec::new(),
        })
    }

    pub fn title(&self) -> &str {
        &self.page.title
    }

    pub fn items(&self) -> Vec<CatalogItem> {
        let mut items = Vec::new();
        if self.page.can_search() {
            items.push(CatalogItem::Search);
        }
        for entry in &self.page.entries {
            for (edition, link) in entry.epubs.iter().enumerate() {
                items.push(CatalogItem::Download {
                    label: download_label(entry, edition),
                    title: entry.title.clone(),
                    author: entry.authors.first().cloned().unwrap_or_default(),
                    url: link.url.clone(),
                });
            }
            for link in &entry.catalogs {
                let label = link
                    .title
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&entry.title)
                    .to_owned();
                items.push(CatalogItem::Subsection {
                    label,
                    url: link.url.clone(),
                });
            }
        }
        if let Some(url) = &self.page.next {
            items.push(CatalogItem::NextPage(url.clone()));
        }
        if let Some(url) = &self.page.previous {
            items.push(CatalogItem::PreviousPage(url.clone()));
        }
        if let Some(url) = &self.page.up {
            items.push(CatalogItem::Up(url.clone()));
        }
        if !self.history.is_empty() {
            items.push(CatalogItem::Back);
            items.push(CatalogItem::Home);
        }
        items
    }

    fn push_history(&mut self, previous: Page) {
        if self.history.len() == MAX_HISTORY {
            self.history.remove(0);
        }
        self.history.push(previous);
    }

    pub fn fetch_page(
        &mut self,
        url: &Url,
        record_history: bool,
        cancel: &Cancellation,
    ) -> Result<(), String> {
        cancel.check().map_err(redacted_error)?;
        let next = self.catalog.page(url, cancel).map_err(redacted_error)?;
        let previous = std::mem::replace(&mut self.page, next);
        if record_history {
            self.push_history(previous);
        }
        Ok(())
    }

    pub fn search(&mut self, query: &str, cancel: &Cancellation) -> Result<(), String> {
        cancel.check().map_err(redacted_error)?;
        let next = self
            .catalog
            .search(&self.page, query, cancel)
            .map_err(redacted_error)?;
        let previous = std::mem::replace(&mut self.page, next);
        self.push_history(previous);
        Ok(())
    }

    pub fn go_back(&mut self) -> bool {
        if let Some(previous) = self.history.pop() {
            self.page = previous;
            true
        } else {
            false
        }
    }

    pub fn go_home(&mut self, cancel: &Cancellation) -> Result<(), String> {
        cancel.check().map_err(redacted_error)?;
        let home = self
            .catalog
            .page(&self.start, cancel)
            .map_err(redacted_error)?;
        self.page = home;
        self.history.clear();
        Ok(())
    }

    /// Download and validate an EPUB directly into `library_dir` under a safe,
    /// non-clobbering filename using Desktop validation limits.
    pub fn download_epub(
        &self,
        acquisition: &Url,
        title: &str,
        library_dir: &Path,
        cancel: &Cancellation,
    ) -> Result<PathBuf, String> {
        cancel.check().map_err(redacted_error)?;
        let name = available_name(library_dir, title, cancel)?;
        self.catalog
            .import_for(
                ImportTarget::Desktop,
                acquisition,
                library_dir,
                &name,
                cancel,
            )
            .map_err(redacted_error)?;
        Ok(library_dir.join(name))
    }
}

fn download_label(entry: &Entry, edition: usize) -> String {
    let mut label = if entry.epubs.len() > 1 {
        format!("EPUB {} · {}", edition + 1, entry.title)
    } else {
        format!("EPUB · {}", entry.title)
    };
    if let Some(author) = entry.authors.first() {
        label.push_str(" — ");
        label.push_str(author);
    }
    label
}

/// Safe unique EPUB filename inside `library_dir`. Never derives path
/// components from server URLs or headers and never overwrites existing files.
pub fn available_name(
    library_dir: &Path,
    title: &str,
    cancel: &Cancellation,
) -> Result<String, String> {
    if !library_dir.metadata().is_ok_and(|m| m.is_dir()) {
        return Err("Choose an existing library folder.".into());
    }
    const MAX_STEM: usize = 90;
    let mut stem = String::from("BookOrbit");
    for word in title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
    {
        let remaining = MAX_STEM - stem.len();
        if remaining < 2 {
            break;
        }
        stem.push(' ');
        stem.push_str(&word[..word.len().min(remaining - 1)]);
    }
    for n in 1..=100 {
        cancel.check().map_err(redacted_error)?;
        let name = if n == 1 {
            format!("{stem}.epub")
        } else {
            format!("{stem} {n}.epub")
        };
        match library_dir.join(&name).symlink_metadata() {
            Ok(_) => continue,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(name),
            Err(error) => return Err(redacted_error(Error::Io(error))),
        }
    }
    Err("No available filename for this book.".into())
}
