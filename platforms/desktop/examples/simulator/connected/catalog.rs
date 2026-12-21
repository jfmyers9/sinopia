//! One BookOrbit origin and one bounded OPDS page per visit to Connect.
use sinopia::networking::{
    Cancellation, Client, Error, MAX_URL, Url,
    opds::{BasicAuth, Catalog, CatalogLimits, Entry, ImportTarget, Page},
};
use std::{
    env,
    io::{self, ErrorKind},
    net::SocketAddr,
    path::{Path, PathBuf},
};

const ROOT: &str = "/api/v1/opds";

pub struct Browser {
    catalog: Catalog,
    page: Page,
}

// Validate the original spelling before URL normalization can remove a path,
// empty userinfo or an escape, or expand a shorthand IP. Permit one final /.
pub(super) fn endpoint(input: &str) -> Option<Url> {
    if input.len() > MAX_URL || !input.is_ascii() {
        return None;
    }
    let (scheme, authority) = input.strip_suffix('/').unwrap_or(input).split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https")
        && !(scheme.eq_ignore_ascii_case("http")
            && authority
                .parse::<SocketAddr>()
                .is_ok_and(|s| s.ip().is_loopback()))
    {
        return None;
    }
    let mut url = Url::parse(input).ok()?;
    let host = url.host_str()?;
    let port = url.port_or_known_default()?;
    if port == 0
        || !(authority.eq_ignore_ascii_case(host)
            || authority.eq_ignore_ascii_case(&format!("{host}:{port}")))
    {
        return None;
    }
    if let Some(domain) = url.domain()
        && (domain.len() > 253
            || domain.split('.').any(|label| {
                !(1..=63).contains(&label.len())
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }))
    {
        return None;
    }
    url.set_path(ROOT);
    (url.as_str().len() <= MAX_URL).then_some(url)
}

// Keep connection advice independent of server text and account details.
// The remaining transfer errors already have redacted Display messages.
fn failure(error: Error) -> io::Error {
    let kind = match error {
        Error::Cancelled => ErrorKind::Interrupted,
        Error::AccessDenied(_) | Error::InvalidCredentials => ErrorKind::PermissionDenied,
        Error::Timeout => ErrorKind::TimedOut,
        Error::Io(ref e) => e.kind(),
        _ => ErrorKind::Other,
    };
    let message = match error {
        Error::InvalidCredentials => "Enter a valid OPDS username and password.",
        Error::AccessDenied(status) if status.as_u16() == 401 => {
            "Sign in or check your OPDS username and password."
        }
        Error::AccessDenied(_) => "Check your account's OPDS access.",
        Error::Status(status) if status.is_server_error() => {
            "BookOrbit is unavailable. Try again later."
        }
        Error::InvalidFeed | Error::Status(_) => "Check the BookOrbit server and OPDS settings.",
        Error::Unavailable | Error::Http => "Check the server address and network connection.",
        Error::Tls => "Check the server's HTTPS certificate.",
        Error::Timeout => "Connection timed out. Try again.",
        _ => return io::Error::new(kind, error.to_string()),
    };
    io::Error::new(kind, message)
}

impl Browser {
    /// Read-only catalog check and first page for in-app setup. None always
    /// means anonymous, even when the process has a legacy OPDS account.
    pub fn connect(
        origin: &str,
        credentials: Option<(&str, &str)>,
        cancel: &Cancellation,
    ) -> io::Result<Self> {
        Self::start(origin, cancel, || {
            credentials
                .map(|(user, password)| BasicAuth::new(user, password))
                .transpose()
        })
    }

    /// Only the explicit CLI configuration may use shell credentials.
    pub fn open(origin: &str, cancel: &Cancellation) -> io::Result<Self> {
        Self::open_with(origin, cancel, |key| env::var(key))
    }

    fn open_with(
        origin: &str,
        cancel: &Cancellation,
        read: impl Fn(&str) -> Result<String, env::VarError>,
    ) -> io::Result<Self> {
        Self::start(origin, cancel, || {
            match (read("SINOPIA_OPDS_USER"), read("SINOPIA_OPDS_PASSWORD")) {
                (Err(env::VarError::NotPresent), Err(env::VarError::NotPresent)) => Ok(None),
                (Ok(user), Ok(password)) => BasicAuth::new(&user, &password).map(Some),
                _ => Err(Error::InvalidCredentials),
            }
        })
    }

    fn start(
        origin: &str,
        cancel: &Cancellation,
        auth: impl FnOnce() -> Result<Option<BasicAuth>, Error>,
    ) -> io::Result<Self> {
        let start = endpoint(origin).ok_or_else(|| {
            crate::invalid("Use an HTTPS server without a path, or HTTP loopback with a port.")
        })?;
        cancel.check().map_err(failure)?;
        let auth = auth().map_err(failure)?;
        let client = Client::same_origin(&start).map_err(failure)?;
        let catalog =
            Catalog::new(client, start, auth, CatalogLimits::default()).map_err(failure)?;
        let page = catalog.start(cancel).map_err(failure)?;
        Ok(Self { catalog, page })
    }

    pub fn title(&self) -> &str {
        &self.page.title
    }

    pub fn items(&self) -> Vec<String> {
        choices(&self.page).map(|choice| choice.label()).collect()
    }

    pub fn can_search(&self) -> bool {
        self.page.can_search()
    }

    pub fn search(&mut self, query: &str, cancel: &Cancellation) -> io::Result<()> {
        cancel.check().map_err(failure)?;
        self.page = self
            .catalog
            .search(&self.page, query, cancel)
            .map_err(failure)?;
        Ok(())
    }

    pub fn is_download(&self, index: usize) -> bool {
        matches!(choices(&self.page).nth(index), Some(Choice::Download(..)))
    }

    pub fn choose(
        &mut self,
        index: usize,
        books: &Path,
        cancel: &Cancellation,
    ) -> io::Result<Option<PathBuf>> {
        cancel.check().map_err(failure)?;
        let choice = choices(&self.page)
            .nth(index)
            .ok_or_else(|| crate::invalid("Unknown catalog item"))?;
        match choice {
            Choice::Page(_, url) => {
                self.page = self.catalog.page(url, cancel).map_err(failure)?;
                Ok(None)
            }
            Choice::Download(entry, edition) => {
                let name = available_name(books, &entry.title, cancel)?;
                self.catalog
                    .import_for(
                        ImportTarget::Device,
                        &entry.epubs[edition].url,
                        books,
                        &name,
                        cancel,
                    )
                    .map_err(failure)?;
                // Keep the same root spelling as the simulator's shelf paths.
                Ok(Some(books.join(name)))
            }
        }
    }
}

enum Choice<'a> {
    Page(&'a str, &'a Url),
    Download(&'a Entry, usize),
}

impl Choice<'_> {
    fn label(&self) -> String {
        match self {
            Self::Page(title, _) => title.to_string(),
            Self::Download(entry, edition) => {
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
        }
    }
}

// Rendering, confirmation and selection use the same zero-based sequence.
// Preserve Atom entry order, with page controls after all entry actions.
fn choices(page: &Page) -> impl Iterator<Item = Choice<'_>> {
    let entries = page.entries.iter().flat_map(|entry| {
        let downloads = (0..entry.epubs.len()).map(move |i| Choice::Download(entry, i));
        downloads.chain(
            entry
                .catalogs
                .iter()
                .map(move |link| Choice::Page(&entry.title, &link.url)),
        )
    });
    let controls = [
        ("Next page", &page.next),
        ("Previous page", &page.previous),
        ("Up", &page.up),
    ];
    entries.chain(
        controls
            .into_iter()
            .filter_map(|(label, link)| link.as_ref().map(|url| Choice::Page(label, url))),
    )
}

// The fixed prefix avoids reserved device basenames. Never derive a path
// from a link, query, response header or user-supplied directory component.
fn available_name(books: &Path, title: &str, cancel: &Cancellation) -> io::Result<String> {
    if !books.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(crate::invalid("Expected a local Books directory"));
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
    // Probe only a bounded number of candidates. The importer independently
    // checks the final name and publishes without replacing a racing file.
    for n in 1..=100 {
        cancel.check().map_err(failure)?;
        let name = if n == 1 {
            format!("{stem}.epub")
        } else {
            format!("{stem} {n}.epub")
        };
        match books.join(&name).symlink_metadata() {
            Ok(_) => continue,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(name),
            Err(error) => return Err(failure(Error::Io(error))),
        }
    }
    Err(io::Error::new(
        ErrorKind::AlreadyExists,
        "No available filename for this book",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
        time::{Duration, Instant},
    };

    const EPUB: &[u8] = include_bytes!("../../../tests/fixtures/the-tide-clock.epub");

    enum Reply<'a> {
        Feed(&'a str),
        File(&'a [u8]),
        Redirect(&'a str),
        Cancel(&'a Cancellation),
        Denied,
    }

    impl Reply<'_> {
        fn send(&self, mut stream: std::net::TcpStream) {
            let (status, extra, bytes) = match self {
                Self::Feed(xml) => {
                    let feed = format!(r#"<feed xmlns="http://www.w3.org/2005/Atom">{xml}</feed>"#);
                    ("200 OK", String::new(), feed.into_bytes())
                }
                Self::File(data) => (
                    "200 OK",
                    "Content-Type: application/epub+zip\r\nContent-Disposition: attachment; filename=../../bad.epub\r\n".into(),
                    data.to_vec(),
                ),
                Self::Redirect(location) => ("302 Found", format!("Location: {location}\r\n"), vec![]),
                Self::Denied => ("401 Unauthorized", String::new(), b"private failure".to_vec()),
                Self::Cancel(token) => {
                    token.cancel();
                    ("200 OK", String::new(), vec![])
                }
            };
            write!(
                stream,
                "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n{extra}\r\n",
                bytes.len()
            )
            .unwrap();
            stream.write_all(&bytes).unwrap();
        }
    }

    // Script the exact requests, including whether Basic is allowed.
    fn fixture(auth: bool, script: &[(&str, Reply<'_>)], run: impl FnOnce(&str)) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        thread::scope(|scope| {
            scope.spawn(|| {
                for (path, reply) in script {
                    let deadline = Instant::now() + Duration::from_secs(5);
                    let stream = loop {
                        match listener.accept() {
                            Ok((socket, _)) => break socket,
                            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                                assert!(Instant::now() < deadline, "missing request");
                                thread::sleep(Duration::from_millis(2));
                            }
                            Err(e) => panic!("fixture failed: {e}"),
                        }
                    };
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut lines = BufReader::new(&stream).lines().map(Result::unwrap);
                    assert_eq!(lines.next().unwrap(), format!("GET {path} HTTP/1.1"));
                    let headers: Vec<_> = lines.take_while(|s| !s.is_empty()).collect();
                    let mut credentials = headers.iter().filter_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("authorization")
                            .then(|| value.trim())
                    });
                    assert!(
                        credentials.next() == auth.then_some("Basic Zml4dHVyZTpwdWJsaWMtdGVzdA=="),
                        "unexpected OPDS authorization"
                    );
                    assert!(credentials.next().is_none());
                    assert!(
                        headers
                            .iter()
                            .all(|line| !line.to_ascii_lowercase().starts_with("x-auth-"))
                    );
                    reply.send(stream);
                }
            });
            run(&origin);
        });
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }

    fn opds_only(key: &str) -> Result<String, env::VarError> {
        match key {
            "SINOPIA_OPDS_USER" => Ok("fixture".into()),
            "SINOPIA_OPDS_PASSWORD" => Ok("public-test".into()),
            _ => panic!("unexpected credential source"),
        }
    }

    #[test]
    fn validate_raw_origin_before_reading_credentials() {
        for (origin, expected) in [
            (
                "https://Books.example.invalid/",
                "https://books.example.invalid/api/v1/opds",
            ),
            ("https://host:8443", "https://host:8443/api/v1/opds"),
            ("http://[::1]:8090", "http://[::1]:8090/api/v1/opds"),
            ("http://127.0.0.1:80/", "http://127.0.0.1/api/v1/opds"),
        ] {
            assert_eq!(endpoint(origin).unwrap().as_str(), expected);
        }
        let cancel = Cancellation::default();
        for origin in [
            "",
            "http://example.invalid:80",
            "http://localhost:80",
            "http://127.0.0.1",
            "http://[::1]",
            "http://127.1:80",
            "http://2130706433:80",
            "http://127.0.0.1:0",
            "https://@host",
            "https://secret@host",
            "https://:secret@host",
            "https://host:0",
            "https://host:0443",
            "https://host:",
            "https://host/api/v1/opds",
            "https://host/..",
            "https://host/a/..",
            "https://host/%2e",
            "https://host//",
            "https://host?",
            "https://host#secret",
            "https://%68ost",
            "https:///host",
            "https://h\nost",
            "https://host\\secret",
            "https://host ",
            "https://bad..host",
            "https://-host",
            "https://127.1",
            "ftp://host",
            &"x".repeat(MAX_URL + 1),
        ] {
            let error = Browser::open_with(origin, &cancel, |_| panic!("read credentials"))
                .err()
                .unwrap();
            assert_eq!(error.kind(), ErrorKind::InvalidInput);
            assert!(!error.to_string().contains("secret"));
        }
        cancel.cancel();
        let err = Browser::open_with("https://host", &cancel, |_| panic!("read credentials"))
            .err()
            .unwrap();
        assert_eq!(err.kind(), ErrorKind::Interrupted);
    }

    #[test]
    fn invalid_credentials_stop_before_http() {
        fixture(false, &[], |origin| {
            for user in ["fixture", "", "bad:user"] {
                let result =
                    Browser::open_with(origin, &Cancellation::default(), |key| match key {
                        "SINOPIA_OPDS_USER" => Ok(user.to_string()),
                        "SINOPIA_OPDS_PASSWORD" if user == "fixture" => {
                            Err(env::VarError::NotPresent)
                        }
                        _ => opds_only(key),
                    });
                assert_eq!(result.err().unwrap().kind(), ErrorKind::PermissionDenied);
            }
            for pair in [
                ("", "secret"),
                ("private", ""),
                ("private:user", "secret"),
                ("private", "bad\nsecret"),
            ] {
                let error = Browser::connect(origin, Some(pair), &Cancellation::default())
                    .err()
                    .unwrap();
                assert_eq!(error.kind(), ErrorKind::PermissionDenied);
                assert_eq!(
                    error.to_string(),
                    "Enter a valid OPDS username and password."
                );
                let debug = format!("{error:?}");
                assert!(!debug.contains("private") && !debug.contains("secret"));
            }
        });
    }

    #[test]
    fn anonymous_check_reads_only_the_root_and_never_retries_with_an_account() {
        let cancel = Cancellation::default();
        let root = r#"<title>Public books</title><link rel="next" href="/more"/>
            <entry><title>Book</title>
            <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/book"/>
            </entry>"#;
        fixture(false, &[(ROOT, Reply::Feed(root))], |origin| {
            let browser = Browser::connect(origin, None, &cancel).unwrap();
            assert_eq!(browser.title(), "Public books");
            assert!(browser.is_download(0));
        });
        for account in [None, Some(("fixture", "public-test"))] {
            fixture(account.is_some(), &[(ROOT, Reply::Denied)], |origin| {
                let error = Browser::connect(origin, account, &cancel).err().unwrap();
                assert_eq!(error.kind(), ErrorKind::PermissionDenied);
                assert_eq!(
                    error.to_string(),
                    "Sign in or check your OPDS username and password."
                );
                let debug = format!("{error:?}");
                for secret in ["fixture", "public-test", "private", "Zml4dHVy", origin] {
                    assert!(!debug.contains(secret));
                }
            });
        }
    }

    #[test]
    fn explicit_connection_validates_origin_and_cancellation_before_credentials() {
        let cancel = Cancellation::default();
        let invalid = Some(("", "secret"));
        let error = Browser::connect("https://private@host", invalid, &cancel)
            .err()
            .unwrap();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        assert!(!error.to_string().contains("private"));
        cancel.cancel();
        let error = Browser::connect("https://host", invalid, &cancel)
            .err()
            .unwrap();
        assert_eq!(error.kind(), ErrorKind::Interrupted);
    }

    #[test]
    fn legacy_configuration_still_reads_only_opds_credentials() {
        fixture(
            true,
            &[(ROOT, Reply::Feed("<title>Legacy</title>"))],
            |origin| {
                let browser =
                    Browser::open_with(origin, &Cancellation::default(), opds_only).unwrap();
                assert_eq!(browser.title(), "Legacy");
            },
        );
    }

    #[test]
    fn nested_catalog_paging_search_and_validated_retry_use_only_opds_auth() {
        let cancel = Cancellation::default();
        let interrupt = Cancellation::default();
        let temp = tempfile::tempdir().unwrap();
        let books = temp.path();
        let existing = books.join("BookOrbit CON Tide Clock.epub");
        fs::write(&existing, b"original").unwrap();
        let root = r#"<title>BookOrbit</title><link rel="next" href="/more"/>
            <entry><title>All books</title><link rel="subsection" type="application/atom+xml" href="opds/books"/></entry>"#;
        let nested = r#"<title>Books</title><link rel="next" href="?page=2"/>"#;
        let second = r#"<title>Page 2</title>
            <link rel="search" type="application/atom+xml" href="search?q={searchTerms}"/>"#;
        let result = r#"<title>Found</title><link rel="prev" href="/older"/><link rel="up" href="/api/v1/opds"/>
            <entry><title>../CON Tide Clock</title><author><name>Sinopia</name></author>
            <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/first?token=private"/>
            <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/second"/></entry>"#;
        fixture(
            true,
            &[
                ("/api/v1/opds", Reply::Feed(root)),
                ("/api/v1/opds/books", Reply::Feed(nested)),
                ("/api/v1/opds/books?page=2", Reply::Feed(second)),
                (
                    "/api/v1/opds/search?q=%C3%89cole+%26+sea",
                    Reply::Feed(result),
                ),
                ("/first?token=private", Reply::Denied),
                ("/second", Reply::Cancel(&interrupt)),
                ("/second", Reply::File(b"bad archive")),
                ("/second", Reply::Redirect("/original")),
                ("/original", Reply::File(EPUB)),
                ("/api/v1/opds", Reply::Feed(root)),
            ],
            |origin| {
                let mut browser =
                    Browser::connect(origin, Some(("fixture", "public-test")), &cancel).unwrap();
                assert_eq!(browser.title(), "BookOrbit");
                assert_eq!(browser.items(), ["All books", "Next page"]);
                assert!(!browser.is_download(0));
                assert!(!browser.can_search());
                assert!(browser.choose(0, books, &cancel).unwrap().is_none());
                assert_eq!(browser.items(), ["Next page"]);
                assert!(browser.choose(0, books, &cancel).unwrap().is_none());
                assert!(browser.can_search());
                assert!(browser.search(&"a".repeat(513), &cancel).is_err());
                assert_eq!(browser.title(), "Page 2");
                browser.search("École & sea", &cancel).unwrap();
                let items = browser.items();
                assert_eq!(
                    items,
                    [
                        "EPUB 1 · ../CON Tide Clock — Sinopia",
                        "EPUB 2 · ../CON Tide Clock — Sinopia",
                        "Previous page",
                        "Up"
                    ]
                );
                assert!(browser.is_download(0) && browser.is_download(1));
                assert!(!browser.is_download(2) && !browser.is_download(usize::MAX));
                assert!(browser.choose(usize::MAX, books, &cancel).is_err());
                let stopped = Cancellation::default();
                stopped.cancel();
                assert_eq!(
                    browser.choose(1, books, &stopped).unwrap_err().kind(),
                    ErrorKind::Interrupted
                );
                let denied = browser.choose(0, books, &cancel).unwrap_err();
                assert_eq!(denied.kind(), ErrorKind::PermissionDenied);
                assert!(!format!("{denied:?}").contains("private"));
                assert_eq!(
                    browser.choose(1, books, &interrupt).unwrap_err().kind(),
                    ErrorKind::Interrupted
                );
                let bad = browser.choose(1, books, &cancel).unwrap_err();
                assert!(bad.to_string().contains("embedded"));
                assert_eq!(browser.items(), items);
                assert_eq!(books.read_dir().unwrap().count(), 1);
                let path = browser.choose(1, books, &cancel).unwrap().unwrap();
                assert_eq!(path, books.join("BookOrbit CON Tide Clock 2.epub"));
                assert_eq!(fs::read(path).unwrap(), EPUB);
                assert_eq!(fs::read(&existing).unwrap(), b"original");
                assert_eq!(books.read_dir().unwrap().count(), 2);
                assert!(browser.choose(3, books, &cancel).unwrap().is_none());
                assert_eq!(browser.title(), "BookOrbit");
            },
        );
    }

    #[test]
    fn refused_or_cancelled_navigation_keeps_the_page_until_an_explicit_retry() {
        let books = tempfile::tempdir().unwrap();
        let cancel = Cancellation::default();
        let interrupted = Cancellation::default();
        let root = r#"<title>Books</title><link rel="next" href="/page"/>"#;
        fixture(
            true,
            &[
                (ROOT, Reply::Feed(root)),
                // The sixth redirect must not result in a seventh request.
                ("/page", Reply::Redirect("/1")),
                ("/1", Reply::Redirect("/2")),
                ("/2", Reply::Redirect("/3")),
                ("/3", Reply::Redirect("/4")),
                ("/4", Reply::Redirect("/5")),
                ("/5", Reply::Redirect("/private")),
                ("/page", Reply::Redirect("/pause")),
                ("/pause", Reply::Cancel(&interrupted)),
                // A new selection gets its own five redirects.
                ("/page", Reply::Redirect("/1")),
                ("/1", Reply::Redirect("/2")),
                ("/2", Reply::Redirect("/3")),
                ("/3", Reply::Redirect("/4")),
                ("/4", Reply::Redirect("/5")),
                ("/5", Reply::Feed("<title>Next</title>")),
            ],
            |origin| {
                let mut browser = Browser::open_with(origin, &cancel, opds_only).unwrap();
                let refused = browser.choose(0, books.path(), &cancel).unwrap_err();
                assert!(refused.to_string().contains("redirect"));
                assert!(!refused.to_string().contains("private"));
                assert_eq!(browser.title(), "Books");
                assert_eq!(browser.items(), ["Next page"]);
                let stopped = browser.choose(0, books.path(), &interrupted).unwrap_err();
                assert_eq!(stopped.kind(), ErrorKind::Interrupted);
                assert_eq!(browser.title(), "Books");
                assert_eq!(browser.items(), ["Next page"]);
                assert!(browser.choose(0, books.path(), &cancel).unwrap().is_none());
                assert_eq!(browser.title(), "Next");
                assert!(books.path().read_dir().unwrap().next().is_none());
            },
        );
    }

    #[test]
    fn safe_names_are_bounded_and_never_follow_links() {
        let root = tempfile::tempdir().unwrap();
        let books = root.path().join("Books");
        fs::create_dir(&books).unwrap();
        let cancel = Cancellation::default();
        let name = available_name(&books, &"../a🦑".repeat(512), &cancel).unwrap();
        assert!(name.len() <= 120);
        assert_eq!(Path::new(&name).components().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let linked = root.path().join("linked");
            symlink(&books, &linked).unwrap();
            assert!(available_name(&linked, "Title", &cancel).is_err());
            symlink(
                root.path().join("missing"),
                books.join("BookOrbit Title.epub"),
            )
            .unwrap();
            assert_eq!(
                available_name(&books, "Title", &cancel).unwrap(),
                "BookOrbit Title 2.epub"
            );
        }
        fs::write(books.join("BookOrbit.epub"), b"keep").unwrap();
        for n in 2..=100 {
            fs::write(books.join(format!("BookOrbit {n}.epub")), b"keep").unwrap();
        }
        assert_eq!(
            available_name(&books, "書", &cancel).unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
    }

    #[test]
    fn other_ports_are_blocked_even_for_direct_and_redirected_downloads() {
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        other.set_nonblocking(true).unwrap();
        let foreign = format!("http://{}/secret", other.local_addr().unwrap());
        let xml = format!(
            r#"<title>Books</title>
            <link rel="search" type="application/atom+xml" href="{foreign}?q={{searchTerms}}"/>
            <entry><title>Read</title>
            <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="{foreign}"/>
            <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/redirect"/>
            <link rel="subsection" type="application/atom+xml" href="{foreign}"/></entry>"#
        );
        let books = tempfile::tempdir().unwrap();
        fixture(
            false,
            &[
                ("/api/v1/opds", Reply::Feed(&xml)),
                ("/redirect", Reply::Redirect(&foreign)),
            ],
            |origin| {
                let cancel = Cancellation::default();
                let mut browser = Browser::open_with(origin, &cancel, |key| {
                    opds_only(key)?;
                    Err(env::VarError::NotPresent)
                })
                .unwrap();
                for index in 0..3 {
                    let error = browser.choose(index, books.path(), &cancel).unwrap_err();
                    assert!(!error.to_string().contains("secret"));
                }
                assert!(browser.search("test", &cancel).is_err());
                assert_eq!(browser.title(), "Books");
                assert_eq!(books.path().read_dir().unwrap().count(), 0);
            },
        );
        assert_eq!(other.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }
}
