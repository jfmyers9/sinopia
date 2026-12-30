//! Protocol-first OPDS 1 Atom catalog browsing, search, and Desktop EPUB import.

use super::config::opds_url;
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
    history: Vec<(Page, usize)>,
    pub focus: usize,
}

/// Interactive row in the OPDS catalog browser.
#[derive(Clone)]
pub enum CatalogItem<'a> {
    Search,
    Download {
        entry: &'a Entry,
        edition: usize,
        url: &'a Url,
    },
    Subsection {
        label: &'a str,
        url: &'a Url,
    },
    NextPage(&'a Url),
    PreviousPage(&'a Url),
    Up(&'a Url),
    Back,
    Home,
    Settings,
    Close,
}

impl CatalogItem<'_> {
    pub fn label(&self) -> String {
        match self {
            Self::Search => "Search catalog…".into(),
            Self::Download { entry, edition, .. } => download_label(entry, *edition),
            Self::Subsection { label, .. } => format!("▸ {label}"),
            Self::NextPage(_) => "Next page".into(),
            Self::PreviousPage(_) => "Previous page".into(),
            Self::Up(_) => "Up".into(),
            Self::Back => "Back".into(),
            Self::Home => "Home".into(),
            Self::Settings => "OPDS settings…".into(),
            Self::Close => "Close".into(),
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
            "OPDS catalog is unavailable. Try again later.".into()
        }
        Error::InvalidFeed | Error::Status(_) => "Check the OPDS feed URL and settings.".into(),
        Error::Unavailable | Error::Http => {
            "Check the OPDS feed address and network connection.".into()
        }
        Error::Tls => "Check the server's HTTPS certificate.".into(),
        Error::Timeout => "Connection timed out. Try again.".into(),
        other => other.to_string(),
    }
}

impl CatalogSession {
    /// Read-only OPDS root fetch. `None` always means anonymous access.
    pub fn connect(
        feed_url: &str,
        credentials: Option<(&str, &str)>,
        cancel: &Cancellation,
    ) -> Result<Self, String> {
        let start = opds_url(feed_url).ok_or_else(|| {
            "Use an HTTPS OPDS feed URL, or HTTP loopback IP with a port.".to_owned()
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
            focus: 0,
        })
    }

    pub fn title(&self) -> &str {
        &self.page.title
    }

    /// Borrow the bounded feed so paging and AX snapshots copy only visible labels.
    pub fn items(&self) -> impl Iterator<Item = CatalogItem<'_>> {
        let entries =
            self.page.entries.iter().flat_map(|entry| {
                let downloads = entry.epubs.iter().enumerate().map(move |(edition, link)| {
                    CatalogItem::Download {
                        entry,
                        edition,
                        url: &link.url,
                    }
                });
                downloads.chain(entry.catalogs.iter().map(move |link| {
                    let label = link
                        .title
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&entry.title);
                    CatalogItem::Subsection {
                        label,
                        url: &link.url,
                    }
                }))
            });
        self.page
            .can_search()
            .then_some(CatalogItem::Search)
            .into_iter()
            .chain(entries)
            .chain(self.page.next.as_ref().map(CatalogItem::NextPage))
            .chain(self.page.previous.as_ref().map(CatalogItem::PreviousPage))
            .chain(self.page.up.as_ref().map(CatalogItem::Up))
            .chain(
                (!self.history.is_empty())
                    .then_some([CatalogItem::Back, CatalogItem::Home])
                    .into_iter()
                    .flatten(),
            )
            .chain([CatalogItem::Settings, CatalogItem::Close])
    }

    fn push_history(&mut self, previous: Page) {
        if self.history.len() == MAX_HISTORY {
            self.history.remove(0);
        }
        self.history.push((previous, self.focus));
        self.focus = 0;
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
        } else {
            self.focus = 0;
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
        if let Some((previous, focus)) = self.history.pop() {
            self.focus = focus;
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
        self.focus = 0;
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
    let mut stem = String::from("OPDS");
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
