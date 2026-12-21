//! BookOrbit-compatible OPDS 1 Atom browsing, search and EPUB acquisition.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use roxmltree::{Document, Node, ParsingOptions};
use sinopia_reader::opds::{
    QueryError, QueryTemplate, SearchTerms,
    transfer::{Destination, Refused, Resource, Transfer},
};

use super::{Cancellation, Client, Error, Operation, Url, check_url, copy_body, http};
use http::{
    Request, Response, StatusCode,
    header::{self, HeaderValue},
};

const ATOM: &str = "http://www.w3.org/2005/Atom";
const XML: &str = "http://www.w3.org/XML/1998/namespace";
const OPENSEARCH: &str = "http://a9.com/-/spec/opensearch/1.1/";
const OPENSEARCH_MEDIA: &str = "application/opensearchdescription+xml";
const ACQUISITION: &str = "http://opds-spec.org/acquisition";
pub(super) const EPUB: &str = "application/epub+zip";

impl From<Refused> for Error {
    fn from(reason: Refused) -> Self {
        match reason {
            Refused::ForeignCatalog => Self::Origin,
            Refused::Downgrade | Refused::RedirectLimit => Self::Redirect,
        }
    }
}

pub struct BasicAuth(HeaderValue);

impl BasicAuth {
    pub fn new(username: &str, password: &str) -> Result<Self, Error> {
        if username.is_empty()
            || password.is_empty()
            || username.contains(':')
            || username.len().saturating_add(password.len()) > 2048
            || username
                .chars()
                .chain(password.chars())
                .any(char::is_control)
        {
            return Err(Error::InvalidCredentials);
        }
        let encoded = STANDARD.encode(format!("{username}:{password}"));
        let mut value = HeaderValue::from_str(&format!("Basic {encoded}"))
            .map_err(|_| Error::InvalidCredentials)?;
        value.set_sensitive(true);
        Ok(Self(value))
    }
}

#[derive(Clone, Copy)]
pub struct CatalogLimits {
    pub feed_bytes: usize,
    pub epub_bytes: usize,
    pub feed_timeout: Duration,
    /// Shared by redirects, streaming and validation until publication.
    pub import_timeout: Duration,
}

impl Default for CatalogLimits {
    fn default() -> Self {
        Self {
            feed_bytes: 1024 * 1024,
            epub_bytes: 64 * 1024 * 1024,
            feed_timeout: Duration::from_secs(15),
            import_timeout: Duration::from_secs(120),
        }
    }
}

pub struct Catalog {
    client: Client,
    start: Url,
    auth: Option<BasicAuth>,
    limits: CatalogLimits,
}

/// Reader used to validate a download before publishing its original bytes.
#[derive(Clone, Copy)]
pub enum ImportTarget {
    Desktop,
    Device,
}

pub struct Page {
    pub title: String,
    pub entries: Vec<Entry>,
    pub next: Option<Url>,
    pub previous: Option<Url>,
    pub up: Option<Url>,
    search: Option<Search>,
}

impl Page {
    /// Whether the page advertises a search format this client recognizes.
    pub fn can_search(&self) -> bool {
        self.search.is_some()
    }
}

enum Search {
    Template(Url),
    Description(Url),
}

pub struct Entry {
    pub title: String,
    pub authors: Vec<String>,
    pub catalogs: Vec<Link>,
    pub epubs: Vec<Link>,
}

pub struct Link {
    pub title: Option<String>,
    pub url: Url,
}

impl Catalog {
    pub fn new(
        client: Client,
        start: Url,
        auth: Option<BasicAuth>,
        limits: CatalogLimits,
    ) -> Result<Self, Error> {
        check_url(&start)?;
        Ok(Self {
            client,
            start,
            auth,
            limits,
        })
    }

    pub fn start(&self, cancel: &Cancellation) -> Result<Page, Error> {
        self.page(&self.start, cancel)
    }

    pub fn page(&self, url: &Url, cancel: &Cancellation) -> Result<Page, Error> {
        let operation = Operation::new(self.limits.feed_timeout, cancel)?;
        self.fetch_page(url, &operation)
    }

    /// Search using the current page's advertisement. A description lookup
    /// and the first result page share the catalog timeout and origin policy.
    pub fn search(&self, page: &Page, query: &str, cancel: &Cancellation) -> Result<Page, Error> {
        let search = page.search.as_ref().ok_or(Error::UnsupportedSearch)?;
        let terms = SearchTerms::new(query).map_err(|error| match error {
            QueryError::TooLong => Error::TooLarge,
            QueryError::Invalid => Error::InvalidSearchQuery,
        })?;
        let operation = Operation::new(self.limits.feed_timeout, cancel)?;
        let mut url = match search {
            Search::Template(url) => url.clone(),
            Search::Description(url) => {
                let (effective_url, bytes) =
                    self.document(url, Resource::SearchDescription, &operation)?;
                description_template(&effective_url, &bytes).ok_or(Error::UnsupportedSearch)?
            }
        };
        let parameters = url.query().ok_or(Error::UnsupportedSearch)?;
        let template =
            QueryTemplate::parse(url.as_str(), parameters).ok_or(Error::UnsupportedSearch)?;
        // Reserve space for the resolved URL outside the query, including '?'.
        let fixed = url.as_str().len() - parameters.len();
        let mut buffer = [0; super::MAX_URL];
        let expanded = template
            .expand(&terms, &mut buffer[fixed..])
            .ok_or(Error::InvalidUrl)?;
        url.set_query(Some(expanded));
        self.fetch_page(&url, &operation)
    }

    fn fetch_page(&self, url: &Url, operation: &Operation<'_>) -> Result<Page, Error> {
        let (effective_url, bytes) = self.document(url, Resource::Feed, operation)?;
        let page = parse_page(&effective_url, &bytes)?;
        operation.remaining()?;
        Ok(page)
    }

    fn document(
        &self,
        url: &Url,
        resource: Resource,
        operation: &Operation<'_>,
    ) -> Result<(Url, Vec<u8>), Error> {
        let (effective_url, mut response) = self.get(url, resource, operation)?;
        let mut bytes = Vec::new();
        copy_body(
            response.body_mut(),
            &mut bytes,
            self.limits.feed_bytes,
            operation,
        )?;
        Ok((effective_url, bytes))
    }

    /// Save to an existing library directory and return the published path.
    /// The basename comes from the local caller, even if the server suggests
    /// a different filename. An existing destination is never replaced.
    pub fn import(
        &self,
        acquisition: &Url,
        directory: &Path,
        basename: &str,
        cancel: &Cancellation,
    ) -> Result<PathBuf, Error> {
        self.import_for(
            ImportTarget::Desktop,
            acquisition,
            directory,
            basename,
            cancel,
        )
    }

    /// Device staging checks first-page ink with both bundled faces under
    /// embedded limits, then walks the remaining spine once with Serif.
    pub fn import_for(
        &self,
        target: ImportTarget,
        acquisition: &Url,
        directory: &Path,
        basename: &str,
        cancel: &Cancellation,
    ) -> Result<PathBuf, Error> {
        let operation = Operation::new(self.limits.import_timeout, cancel)?;
        let destination = super::import::destination(directory, basename)?;
        let (_, mut response) = self.get(acquisition, Resource::Acquisition, &operation)?;
        let headers = response.headers();
        if headers.contains_key(header::CONTENT_RANGE)
            || headers.get(header::CONTENT_TYPE).is_some_and(|value| {
                value.to_str().map_or(true, |value| {
                    !media_type(value, EPUB) && !media_type(value, "application/octet-stream")
                })
            })
        {
            return Err(Error::InvalidEpub);
        }
        super::import::save(
            response.body_mut(),
            &destination,
            self.limits.epub_bytes,
            target,
            &operation,
        )
    }

    fn get(
        &self,
        url: &Url,
        resource: Resource,
        operation: &Operation<'_>,
    ) -> Result<(Url, Response<ureq::Body>), Error> {
        let accept = match resource {
            Resource::Feed => ATOM_MEDIA,
            Resource::SearchDescription => OPENSEARCH_MEDIA,
            Resource::Acquisition => EPUB,
        };
        let origin = self.start.origin();
        let destination = |url: &Url| -> Result<Destination, Error> {
            check_url(url)?;
            Ok(Destination {
                catalog_origin: url.origin() == origin,
                https: url.scheme() == "https",
            })
        };
        let mut transfer =
            Transfer::start(resource, self.start.scheme() == "https", destination(url)?)?;
        let mut url = url.clone();
        loop {
            operation.remaining()?;
            let mut request = Request::get(url.as_str()).header(header::ACCEPT, accept);
            if transfer.may_send_credentials()
                && let Some(auth) = &self.auth
            {
                request = request.header(header::AUTHORIZATION, auth.0.clone());
            }
            let response = self.client.open(
                request
                    .body(Vec::new())
                    .map_err(|_| Error::InvalidRequest)?,
                0,
                operation,
            )?;

            match response.status() {
                StatusCode::OK => {
                    if response
                        .headers()
                        .get_all(header::CONTENT_ENCODING)
                        .iter()
                        .any(|value| !value.as_bytes().eq_ignore_ascii_case(b"identity"))
                    {
                        return Err(Error::Http);
                    }
                    return Ok((url, response));
                }
                status if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) => {
                    let location = response
                        .headers()
                        .get(header::LOCATION)
                        .and_then(|value| value.to_str().ok())
                        .ok_or(Error::Redirect)?;
                    if location.len() > super::MAX_URL {
                        return Err(Error::Redirect);
                    }
                    let next = url.join(location).map_err(|_| Error::Redirect)?;
                    transfer = transfer.redirect(destination(&next)?)?;
                    url = next;
                }
                status @ (StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
                    return Err(Error::AccessDenied(status));
                }
                status => return Err(Error::Status(status)),
            }
        }
    }
}

const ATOM_MEDIA: &str = "application/atom+xml";

fn parse_xml(bytes: &[u8]) -> Option<Document<'_>> {
    let xml = std::str::from_utf8(bytes).ok()?;
    Document::parse_with_options(
        xml,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 16_384,
            ..ParsingOptions::default()
        },
    )
    .ok()
}

fn parse_page(url: &Url, bytes: &[u8]) -> Result<Page, Error> {
    let doc = parse_xml(bytes).ok_or(Error::InvalidFeed)?;
    let feed = doc.root_element();
    if !feed.has_tag_name((ATOM, "feed")) {
        return Err(Error::InvalidFeed);
    }
    let base = xml_base(url, feed).ok_or(Error::InvalidFeed)?;
    let page_link = |relation| {
        children(feed, "link")
            .filter(|node| relations(*node).any(|rel| rel == relation))
            .find_map(|node| link(&base, node))
            .map(|link| link.url)
    };
    let mut entries = Vec::new();
    for node in children(feed, "entry") {
        if entries.len() == 256 {
            return Err(Error::TooLarge);
        }
        let Some(base) = xml_base(&base, node) else {
            continue;
        };
        let mut entry = Entry {
            title: child_text(node, "title").unwrap_or_else(|| "Untitled".into()),
            authors: children(node, "author")
                .filter_map(|n| child_text(n, "name"))
                .take(16)
                .collect(),
            catalogs: Vec::new(),
            epubs: Vec::new(),
        };
        for node in children(node, "link") {
            let mime = node.attribute("type").unwrap_or_default();
            let links = if media_type(mime, EPUB)
                && relations(node).any(|rel| {
                    rel == ACQUISITION
                        || rel
                            .strip_prefix(ACQUISITION)
                            .is_some_and(|suffix| suffix.starts_with('/'))
                }) {
                &mut entry.epubs
            } else if media_type(mime, ATOM_MEDIA)
                && relations(node).any(|rel| matches!(rel, "subsection" | "alternate"))
            {
                &mut entry.catalogs
            } else {
                continue;
            };
            if let Some(link) = link(&base, node) {
                if links.len() == 16 {
                    return Err(Error::TooLarge);
                }
                links.push(link);
            }
        }
        entries.push(entry);
    }
    Ok(Page {
        title: child_text(feed, "title").unwrap_or_else(|| "OPDS".into()),
        entries,
        next: page_link("next"),
        previous: page_link("previous").or_else(|| page_link("prev")),
        up: page_link("up"),
        search: advertised_search(&base, feed),
    })
}

fn advertised_search(base: &Url, feed: Node<'_, '_>) -> Option<Search> {
    let mut description = None;
    for node in children(feed, "link").filter(|node| relations(*node).any(|rel| rel == "search")) {
        let Some(href) = node.attribute("href") else {
            continue;
        };
        let Some(base) = xml_base(base, node) else {
            continue;
        };
        let mime = node.attribute("type").unwrap_or_default();
        if media_type(mime, ATOM_MEDIA)
            && let Some(url) = search_template(&base, href)
        {
            return Some(Search::Template(url));
        }
        if description.is_none() && media_type(mime, OPENSEARCH_MEDIA) && !href.contains(['{', '}'])
        {
            description = resolve(&base, href);
        }
    }
    description.map(Search::Description)
}

fn description_template(url: &Url, bytes: &[u8]) -> Option<Url> {
    let doc = parse_xml(bytes)?;
    let root = doc.root_element();
    if !root.has_tag_name((OPENSEARCH, "OpenSearchDescription")) {
        return None;
    }
    let base = xml_base(url, root)?;
    root.children().find_map(|node| {
        if !node.has_tag_name((OPENSEARCH, "Url"))
            || !media_type(node.attribute("type")?, ATOM_MEDIA)
            || !node
                .attribute("rel")
                .unwrap_or("results")
                .split_ascii_whitespace()
                .any(|rel| rel == "results")
            || !node
                .attribute("method")
                .unwrap_or("GET")
                .eq_ignore_ascii_case("GET")
        {
            return None;
        }
        search_template(&xml_base(&base, node)?, node.attribute("template")?)
    })
}

fn search_template(base: &Url, template: &str) -> Option<Url> {
    let url = resolve(base, template)?;
    QueryTemplate::parse(template, url.query()?)?;
    Some(url)
}

fn children<'a, 'input>(
    node: Node<'a, 'input>,
    name: &str,
) -> impl Iterator<Item = Node<'a, 'input>> {
    node.children()
        .filter(move |child| child.has_tag_name((ATOM, name)))
}

fn child_text(node: Node<'_, '_>, name: &str) -> Option<String> {
    let value = children(node, name).next()?.text()?.trim();
    (!value.is_empty()).then(|| display_text(value))
}

fn display_text(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control())
        .take(512)
        .collect()
}

fn relations<'a>(node: Node<'a, '_>) -> impl Iterator<Item = &'a str> {
    node.attribute("rel")
        .unwrap_or("alternate")
        .split_ascii_whitespace()
}

fn xml_base(base: &Url, node: Node<'_, '_>) -> Option<Url> {
    match node.attribute((XML, "base")) {
        Some(href) => resolve(base, href),
        None => Some(base.clone()),
    }
}

fn link(base: &Url, node: Node<'_, '_>) -> Option<Link> {
    Some(Link {
        title: node.attribute("title").map(display_text),
        url: resolve(&xml_base(base, node)?, node.attribute("href")?)?,
    })
}

fn resolve(base: &Url, href: &str) -> Option<Url> {
    if href.is_empty() || href.len() > super::MAX_URL {
        return None;
    }
    let url = base.join(href).ok()?;
    check_url(&url).ok()?;
    Some(url)
}

fn media_type(value: &str, expected: &str) -> bool {
    value
        .split(';')
        .next()
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case(expected))
}
