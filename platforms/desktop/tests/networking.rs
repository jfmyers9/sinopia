#![cfg(feature = "networking")]

use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    process::{Command, Output, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use sinopia::networking::{
    Cancellation, Client, Error, Limits, Url,
    http::{Request, StatusCode},
    opds::{BasicAuth, Catalog, CatalogLimits, ImportTarget},
    run_device_opds_with_cancel, run_opds, run_opds_with_cancel,
};
use tempfile::tempdir;

#[path = "networking/recovery.rs"]
mod recovery;

const EPUB: &[u8] = include_bytes!("fixtures/the-tide-clock.epub");
const ROOT: &str = "/api/v1/opds";
const BASIC: &str = "Basic Zml4dHVyZTpwdWJsaWMtdGVzdA==";

struct Incoming {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Incoming {
    fn header(&self, key: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }
}

struct Server {
    addr: SocketAddr,
    done: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Server {
    fn fixture(handler: impl Fn(Incoming, &mut TcpStream) + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let done = Arc::new(AtomicBool::new(false));
        let stop = done.clone();
        let worker = thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // Accepted sockets can inherit O_NONBLOCK on BSD and macOS.
                        // The request parser expects blocking reads with a deadline.
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        stream
                            .set_write_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        if let Some(request) = receive(&mut stream) {
                            handler(request, &mut stream);
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(e) => panic!("fixture accept: {e}"),
                }
            }
        });
        Self {
            addr,
            done,
            worker: Some(worker),
        }
    }

    fn url(&self, path: &str) -> Url {
        Url::parse(&format!("http://{}{path}", self.addr)).unwrap()
    }

    fn catalog(&self, limits: CatalogLimits) -> Catalog {
        Catalog::new(
            Client::default(),
            self.url(ROOT),
            Some(BasicAuth::new("fixture", "public-test").unwrap()),
            limits,
        )
        .unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        let result = self.worker.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}

fn receive(stream: &mut TcpStream) -> Option<Incoming> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let mut request = line.split_whitespace();
    let method = request.next()?.to_owned();
    let path = request.next()?.to_owned();
    let mut headers = Vec::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line.trim().is_empty() {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        headers.push((key.to_owned(), value.trim().to_owned()));
    }
    let mut message = Incoming {
        method,
        path,
        headers,
        body: Vec::new(),
    };
    let size = message
        .header("content-length")
        .map_or(0, |s| s.parse().unwrap());
    message.body.resize(size, 0);
    reader.read_exact(&mut message.body).ok()?;
    Some(message)
}

fn respond(stream: &mut TcpStream, status: &str, headers: &str, bytes: &[u8]) {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n",
        bytes.len(),
    )
    .unwrap();
    stream.write_all(bytes).unwrap();
}

fn feed(stream: &mut TcpStream, xml: &str) {
    let xml = format!(r#"<feed xmlns="http://www.w3.org/2005/Atom">{xml}</feed>"#);
    respond(
        stream,
        "200 OK",
        "Content-Type: application/atom+xml\r\n",
        xml.as_bytes(),
    );
}

#[test]
fn terminal_rejects_invalid_endpoints_and_honors_pre_cancelled_transfers() {
    let directory = tempdir().unwrap();
    for endpoint in [
        "bad URL".to_owned(),
        format!("http://127.0.0.1/{}", "a".repeat(4096)),
    ] {
        let error = run_opds(&endpoint, directory.path()).unwrap_err();
        assert!(matches!(
            error.downcast_ref::<Error>(),
            Some(Error::InvalidUrl)
        ));
    }
    let server = Server::fixture(|_, _| panic!("cancelled command contacted the catalog"));
    let cancel = Cancellation::default();
    cancel.cancel();
    for run in [run_opds_with_cancel, run_device_opds_with_cancel] {
        let error = run(server.url(ROOT).as_str(), directory.path(), &cancel).unwrap_err();
        assert!(matches!(
            error.downcast_ref::<Error>(),
            Some(Error::Cancelled)
        ));
    }
}

// Repack the committed fixture with valid ZIP lengths and CRCs. Isolate
// package limits from page layout and from corruption late in the spine.
fn device_fixture(case: &str) -> Vec<u8> {
    let output = std::process::Command::new("python3")
        .args([
            "-I",
            "-c",
            r#"
import io, sys, zipfile
case = sys.argv[1]
blob = io.BytesIO()
with zipfile.ZipFile(sys.argv[2]) as src, zipfile.ZipFile(blob, "w") as dst:
    for entry in src.infolist():
        data = src.read(entry)
        if case == "retry":
            if entry.filename.endswith(".opf"):
                data = data.replace(b"The Tide Clock", b"The Lantern")
            if entry.filename.endswith("part 1.xhtml"):
                data = b"<html><body><p>The lantern lit the jetty.</p></body></html>"
        if case == "metadata" and entry.filename.endswith(".opf"):
            data += b" " * (256 * 1024)
        if entry.filename.endswith("part 1.xhtml"):
            if case in ("serif-only", "sans-only"):
                # Leave one line with just enough room for a single letter
                # in one face. Zero-width spaces keep both pages nonempty.
                tail = "\u200as" if case == "serif-only" else "\u2009f"
                text = "\u200b<br/>" * 21 + "\u2003" * 17 + tail
                data = f"<html><body>{text}</body></html>".encode()
            if case == "layout":
                data = ("<html><body>a" + "\u0301" * 17000 + "</body></html>").encode()
            if case == "stream":
                data = b"<html><body></body></html>"
        if case == "stream" and entry.filename.endswith("part 2.xhtml"):
            data = b"<html><body><p>" + b"The sea. " * 60000 + b"</p></body></html>"
        if case == "graphic" and entry.filename.endswith(".xhtml") and "part " in entry.filename:
            data = b'<html><body><svg xmlns="http://www.w3.org/2000/svg"><circle cx="50" cy="50" r="30"/></svg></body></html>'
        if case == "late" and entry.filename.endswith("part 3.xhtml"):
            data = b"<html><body><p>broken"
        dst.writestr(entry, data)
sys.stdout.buffer.write(blob.getvalue())
"#,
            case,
        ])
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/the-tide-clock.epub"
        ))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[cfg(feature = "window")]
#[test]
fn diagram_only_import_is_readable_on_desktop_but_not_the_text_only_device() {
    let bytes = device_fixture("graphic");
    let server = Server::fixture(move |_, stream| respond(stream, "200 OK", "", &bytes));
    let catalog = server.catalog(CatalogLimits::default());
    let directory = tempdir().unwrap();
    let url = server.url("/book");
    let cancel = Cancellation::default();
    let name = "Figures.epub";
    assert!(matches!(
        catalog.import_for(ImportTarget::Device, &url, directory.path(), name, &cancel),
        Err(Error::DeviceIncompatible)
    ));
    assert!(
        catalog
            .import(&url, directory.path(), name, &cancel)
            .unwrap()
            .is_file()
    );
}

#[test]
fn device_import_requires_ink_in_each_bundled_face() {
    use sinopia_core::{Publication, TextReader, TextStyle, View};
    use std::rc::Rc;

    const SERIF: &[u8] = sinopia_fonts::SERIF;
    for (case, expected) in [("serif-only", [true, false]), ("sans-only", [false, true])] {
        let bytes = device_fixture(case);
        // Confirm which font wraps the only visible letter onto page two.
        // Removing either face from validation must fail one of these cases.
        let limits = sinopia_reader::Limits::embedded();
        let ink = [SERIF, sinopia_device::typography::SANS].map(|font| {
            let book = Publication::with_limits(bytes.as_slice(), limits.epub).unwrap();
            let mut frame = limits.frame(480, 800).unwrap();
            let reader =
                TextReader::from_publication(Rc::new(book), 0, font, &frame, TextStyle::new(24))
                    .unwrap();
            assert!(!reader.page_text().trim().is_empty());
            reader.render(&mut frame);
            frame.pixels().iter().any(|&byte| byte != 255)
        });
        assert_eq!(ink, expected, "{case}");

        let server = Server::fixture(move |_, stream| respond(stream, "200 OK", "", &bytes));
        let catalog = server.catalog(CatalogLimits::default());
        let directory = tempdir().unwrap();
        let url = server.url("/book");
        let cancel = Cancellation::default();
        let name = "Test.epub";
        let result =
            catalog.import_for(ImportTarget::Device, &url, directory.path(), name, &cancel);
        assert!(
            matches!(result, Err(Error::DeviceIncompatible)),
            "{case}: {result:?}"
        );
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
        assert!(
            catalog
                .import(&url, directory.path(), name, &cancel)
                .unwrap()
                .is_file()
        );
    }
}

#[test]
fn device_import_checks_package_and_page_before_publishing_and_keeps_regular_imports() {
    let metadata = device_fixture("metadata");
    let layout = device_fixture("layout");
    let late = device_fixture("late");
    let server = Server::fixture(move |request, stream| {
        let book = match request.path.as_str() {
            "/metadata" => &metadata,
            "/layout" => &layout,
            "/late" => &late,
            _ => panic!("unexpected request"),
        };
        respond(stream, "200 OK", "", book);
    });
    let catalog = server.catalog(CatalogLimits::default());
    let cancel = Cancellation::default();
    let directory = tempdir().unwrap();
    for (route, name) in [
        ("/metadata", "Large.epub"),
        ("/layout", "Layout.epub"),
        ("/late", "Late.epub"),
    ] {
        let url = server.url(route);
        let result =
            catalog.import_for(ImportTarget::Device, &url, directory.path(), name, &cancel);
        assert!(
            matches!(result, Err(Error::DeviceIncompatible)),
            "{route}: {result:?}"
        );
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
    }
    for (route, name) in [("/metadata", "Large.epub"), ("/layout", "Layout.epub")] {
        assert!(
            catalog
                .import(&server.url(route), directory.path(), name, &cancel)
                .unwrap()
                .is_file()
        );
    }
}

#[test]
fn device_import_streams_past_empty_items_and_never_overwrites() {
    let bytes = device_fixture("stream");
    let body = bytes.clone();
    let directory = tempdir().unwrap();
    let existing = directory.path().join("Race.epub");
    let racing_path = existing.clone();
    let server = Server::fixture(move |request, stream| match request.path.as_str() {
        "/stream" => respond(stream, "200 OK", "", &body),
        "/race" => {
            fs::write(&racing_path, b"keep").unwrap();
            respond(stream, "200 OK", "", EPUB);
        }
        _ => panic!("unexpected request"),
    });
    let catalog = server.catalog(CatalogLimits::default());
    let cancel = Cancellation::default();
    let import = |route, name| {
        catalog.import_for(
            ImportTarget::Device,
            &server.url(route),
            directory.path(),
            name,
            &cancel,
        )
    };
    // Count only live Rust heap on the importing thread. The fixture, server
    // and client are already constructed. This uses HTTP over loopback.
    let peak = allocation_counter::measure(|| {
        import("/stream", "Long.epub").unwrap();
    })
    .bytes_max;
    println!("Device import peak heap {peak} bytes");
    assert!(peak <= 384 * 1024, "{peak}");
    assert_eq!(fs::read(directory.path().join("Long.epub")).unwrap(), bytes);
    for route in ["/race", "/must-not-connect"] {
        assert!(
            matches!(import(route, "Race.epub"), Err(Error::Io(error)) if error.kind() == io::ErrorKind::AlreadyExists)
        );
    }
    assert_eq!(fs::read(existing).unwrap(), b"keep");
    assert!(matches!(
        import("/must-not-connect", "../escape.epub"),
        Err(Error::UnsafeName)
    ));
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
    #[cfg(unix)]
    {
        let missing = directory.path().join("Missing.epub");
        std::os::unix::fs::symlink(&missing, directory.path().join("Link.epub")).unwrap();
        assert!(
            matches!(import("/must-not-connect", "Link.epub"), Err(Error::Io(error)) if error.kind() == io::ErrorKind::AlreadyExists)
        );
        assert!(!missing.exists());
    }
}

#[test]
fn browses_bookorbit_sections_and_pages_and_preserves_epub_bytes() {
    // Synthetic feed uses BookOrbit's public route and relation shapes.
    let server = Server::fixture(|request, stream| {
        assert_eq!(request.header("authorization"), Some(BASIC));
        match request.path.as_str() {
            ROOT => feed(
                stream,
                r#"
                <title>BookOrbit</title>
                <entry><title>All Books</title>
                <link rel="subsection" type="application/atom+xml;profile=opds-catalog;kind=acquisition"
                    href="/api/v1/opds/catalog?page=1&amp;size=1"/></entry>"#,
            ),
            "/api/v1/opds/catalog?page=1&size=1" => feed(
                stream,
                r#"
                <title>First Page</title>
                <link rel="next" href="?page=2&amp;size=1"/>
                <entry><title>Other format</title>
                <link rel="http://opds-spec.org/acquisition" href="7/download?fileId=2" type="application/pdf"/>
                </entry>"#,
            ),
            "/api/v1/opds/catalog?page=2&size=1" => feed(
                stream,
                r#"
                <title>Second Page</title>
                <link rel="previous" href="?page=1&amp;size=1"/>
                <entry><title>The Tide &amp; Clock</title><author><name>Test Author</name></author>
                <link rel="http://opds-spec.org/acquisition" type="application/epub+zip"
                    href="8/download?fileId=3&amp;variant=original" title="EPUB (original)"/>
                </entry>"#,
            ),
            "/api/v1/opds/8/download?fileId=3&variant=original" => respond(
                stream,
                "200 OK",
                "Content-Type: application/epub+zip\r\nContent-Disposition: attachment; filename=\"../../escape.epub\"\r\n",
                EPUB,
            ),
            _ => panic!("unexpected fixture path {}", request.path),
        }
    });
    let cancel = Cancellation::default();
    let catalog = server.catalog(CatalogLimits::default());
    let root = catalog.start(&cancel).unwrap();
    assert_eq!(root.title, "BookOrbit");
    let first = catalog
        .page(&root.entries[0].catalogs[0].url, &cancel)
        .unwrap();
    assert_eq!(first.title, "First Page");
    assert!(first.entries[0].epubs.is_empty());
    let second = catalog.page(first.next.as_ref().unwrap(), &cancel).unwrap();
    assert_eq!(
        second.previous,
        Some(root.entries[0].catalogs[0].url.clone())
    );
    assert_eq!(second.entries[0].title, "The Tide & Clock");
    assert_eq!(second.entries[0].authors, ["Test Author"]);
    let directory = tempdir().unwrap();
    let path = catalog
        .import(
            &second.entries[0].epubs[0].url,
            directory.path(),
            "The Tide Clock.epub",
            &cancel,
        )
        .unwrap();
    drop(server);
    assert_eq!(
        path,
        directory
            .path()
            .canonicalize()
            .unwrap()
            .join("The Tide Clock.epub")
    );
    assert_eq!(fs::read(&path).unwrap(), EPUB);
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    let mut folder = sinopia_storage::library::Folder::new(directory.path());
    assert!(folder.advance(8.try_into().unwrap()).unwrap());
    assert_eq!(folder.library().len(), 1);

    // Reopen the local copy in a fresh reader process with the fixture offline.
    let export = std::process::Command::new(env!("CARGO_BIN_EXE_sinopia"))
        .arg(&path)
        .args(["--output", "-"])
        .env("SINOPIA_CACHE_DIR", "")
        .output()
        .unwrap();
    assert!(
        export.status.success(),
        "{}",
        String::from_utf8_lossy(&export.stderr)
    );
    let pixels = export.stdout.strip_prefix(b"P5\n480 800\n255\n").unwrap();
    assert_eq!(pixels.len(), 480 * 800);
    assert!(pixels.iter().any(|&pixel| pixel < 255));
}

#[test]
fn desktop_command_imports_a_book_that_opens_offline() {
    for mode in ["--opds", "--opds-device"] {
        check_offline_import(mode);
    }
}

fn terminal(mode: &str, server: &Server, library: &Path, input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sinopia"))
        .args([mode, server.url(ROOT).as_str()])
        .arg(library)
        .env_remove("SINOPIA_OPDS_USER")
        .env_remove("SINOPIA_OPDS_PASSWORD")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{result:?}");
    result
}

fn check_offline_import(mode: &str) {
    let library = tempdir().unwrap();
    let book = library.path().join("Clock.epub");
    let server = Server::fixture(|request, stream| match request.path.as_str() {
        ROOT => feed(
            stream,
            r#"<title>Books</title>
            <entry><title>The Tide Clock</title>
            <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/book"/>
            </entry>"#,
        ),
        "/book" => respond(
            stream,
            "200 OK",
            "Content-Type: application/epub+zip\r\n",
            EPUB,
        ),
        _ => panic!("unexpected request"),
    });
    let result = terminal(mode, &server, library.path(), "1\nClock.epub\nq\n");
    assert_eq!(
        String::from_utf8_lossy(&result.stdout).contains("Device import"),
        mode == "--opds-device"
    );
    assert_eq!(fs::read(&book).unwrap(), EPUB);
    drop(server);
    let page = Command::new(env!("CARGO_BIN_EXE_sinopia"))
        .arg(book)
        .args([
            "--output",
            "-",
            "--embedded-limits",
            "--pixel-format",
            "mono1",
        ])
        .env("SINOPIA_CACHE_DIR", "")
        .output()
        .unwrap();
    assert!(page.status.success(), "{:?}", page.stderr);
    assert!(page.stdout.starts_with(b"P5\n480 800\n255\n"));
}

#[test]
fn local_filter_keeps_original_numbers_and_never_requests_hidden_links() {
    for mode in ["--opds", "--opds-device"] {
        let (sent, requests) = std::sync::mpsc::channel();
        let server = Server::fixture(move |request, stream| {
            sent.send(request.path.clone()).unwrap();
            match request.path.as_str() {
                ROOT => feed(
                    stream,
                    r#"<title>Browse</title>
                    <link rel="next" href="/more"/>
                    <link rel="search" href="/search?q={searchTerms}" type="application/atom+xml"/>
                    <entry><title>Series</title>
                        <link rel="subsection" type="application/atom+xml" href="/series"/></entry>
                    <entry><title>Another book</title>
                        <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/other"/></entry>
                    <entry><title>Été</title>
                        <author><name>Åsa</name></author><author><name>時計</name></author>
                        <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/one" title="First"/>
                        <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/two" title="Second"/></entry>"#,
                ),
                "/two" => respond(stream, "200 OK", "", EPUB),
                "/more" => feed(
                    stream,
                    r#"<title>More</title><link rel="previous" href="/"/>
                    <entry><title>Winter</title>
                        <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/winter"/></entry>"#,
                ),
                _ => panic!("unexpected request"),
            }
        });
        let library = tempdir().unwrap();
        let input = concat!(
            "f\nété\u{3000}時計 åsa\n", // title and both authors
            "s\n\n2\n3\n",              // cancel remote search, try hidden choices
            "5\n\n5\nSummer.epub\n",    // cancel a save, then acquire the second edition
            "f\nabsent\n5\nf\n\n",      // reject the now-hidden number and clear
            "f\nabsent\n1\nq\n",        // navigate with no matching entries
        );
        let result = terminal(mode, &server, library.path(), input);
        drop(server);
        assert_eq!(requests.iter().collect::<Vec<_>>(), [ROOT, "/two", "/more"]);
        assert_eq!(fs::read(library.path().join("Summer.epub")).unwrap(), EPUB);
        let stdout = String::from_utf8(result.stdout).unwrap();
        let stderr = String::from_utf8(result.stderr).unwrap();
        assert_eq!(stderr.matches("Unknown selection").count(), 3);
        let filtered = stdout
            .split_once("Page filter: été\u{3000}時計 åsa")
            .unwrap()
            .1;
        let (shown, rest) = filtered.split_once("Page filter: absent").unwrap();
        assert!(!shown.contains("Series") && !shown.contains("Another book"));
        assert!(shown.contains("4. Été — Åsa, 時計 [First]"));
        assert!(shown.contains("5. Été — Åsa, 時計 [Second]"));
        assert!(rest.contains("No matching entries on this page"));
        assert!(rest.contains("2. Series\n3. Another book"));
        assert!(rest.contains("More\n1. Previous page\n2. Winter"));
    }
}

#[test]
fn local_filter_works_without_advertised_search_and_stops_at_eof() {
    let server = Server::fixture(|request, stream| {
        assert_eq!(request.path, ROOT);
        feed(
            stream,
            r#"<title>Catalog</title><entry><title>海</title>
            <link rel="subsection" type="application/atom+xml" href="/private-token"/>
            </entry>"#,
        );
    });
    let library = tempdir().unwrap();
    let input = format!(
        "f\nprivate-token\nf\n{}\nf\nbad\u{1b}term\nf\n海\nf\n",
        "海".repeat(171)
    );
    let result = terminal("--opds", &server, library.path(), &input);
    let stdout = String::from_utf8(result.stdout).unwrap();
    assert!(!stdout.contains("s to search"));
    assert_eq!(
        stdout.matches("No matching entries on this page").count(),
        3
    );
    assert_eq!(stdout.matches("1. 海").count(), 2);
    assert!(!stdout.contains('\u{1b}'));
    assert_eq!(
        String::from_utf8_lossy(&result.stderr)
            .matches("512 UTF-8 bytes")
            .count(),
        2
    );
    assert_eq!(fs::read_dir(library.path()).unwrap().count(), 0);
}

#[test]
fn searches_bookorbit_inline_and_description_links_then_paginates_and_imports() {
    const QUERY: &str = "The Tide & 時計 + #%/=?";
    const ENCODED: &str = "The+Tide+%26+%E6%99%82%E8%A8%88+%2B+%23%25%2F%3D%3F";
    let server = Server::fixture(move |request, stream| {
        assert_eq!(request.header("authorization"), Some(BASIC));
        assert_eq!(request.method, "GET");
        match request.path.as_str() {
            ROOT => feed(
                stream,
                r#"
                <link rel="search" type="application/opensearchdescription+xml" href="/unused"/>
                <link rel="search" type="application/atom+xml" href="/results?scope=all&amp;q={searchTerms}"/>"#,
            ),
            "/description-only" => feed(
                stream,
                r#"
                <link rel="search" type="application/opensearchdescription+xml" href="/definition"/>"#,
            ),
            "/definition" => respond(stream, "302 Found", "Location: /defs/search.xml\r\n", b""),
            "/defs/search.xml" => {
                assert_eq!(
                    request.header("accept"),
                    Some("application/opensearchdescription+xml")
                );
                respond(stream, "200 OK", "Content-Type: application/opensearchdescription+xml\r\n", br#"
                    <OpenSearchDescription xmlns="http://a9.com/-/spec/opensearch/1.1/" xml:base="../">
                        <Url type="text/html" template="/unused?q={searchTerms}"/>
                        <Url type="application/atom+xml" rel="suggestions" template="/unused?q={searchTerms}"/>
                        <Url type="application/atom+xml" method="POST" template="/unused?q={searchTerms}"/>
                        <Url type="application/atom+xml;profile=opds-catalog;kind=acquisition"
                            template="results?scope=all&amp;q={searchTerms}"/>
                    </OpenSearchDescription>"#);
            }
            path if path == format!("/results?scope=all&q={ENCODED}") => feed(
                stream,
                &format!(
                    r#"
                <title>Results one</title><link rel="next" href="?scope=all&amp;q={ENCODED}&amp;page=2"/>"#
                ),
            ),
            path if path == format!("/results?scope=all&q={ENCODED}&page=2") => feed(
                stream,
                r#"
                <title>Results two</title><entry><title>The Tide Clock</title>
                <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/book"/>
                </entry>"#,
            ),
            "/book" => respond(
                stream,
                "200 OK",
                "Content-Type: application/epub+zip\r\n",
                EPUB,
            ),
            path => panic!("unexpected search request {path}"),
        }
    });
    let catalog = server.catalog(CatalogLimits::default());
    let cancel = Cancellation::default();
    let directory = tempdir().unwrap();
    for (start, basename) in [
        (ROOT, "Inline.epub"),
        ("/description-only", "Description.epub"),
    ] {
        let start = catalog.page(&server.url(start), &cancel).unwrap();
        assert!(start.can_search());
        let first = catalog.search(&start, QUERY, &cancel).unwrap();
        assert_eq!(first.title, "Results one");
        let second = catalog.page(first.next.as_ref().unwrap(), &cancel).unwrap();
        assert_eq!(second.title, "Results two");
        let file = catalog
            .import(
                &second.entries[0].epubs[0].url,
                directory.path(),
                basename,
                &cancel,
            )
            .unwrap();
        assert_eq!(fs::read(file).unwrap(), EPUB);
    }
}

#[test]
fn search_rejects_unsupported_advertisements_and_bounds_input() {
    let server = Server::fixture(|request, stream| match request.path.as_str() {
        ROOT => feed(stream, "<title>Browse only</title>"),
        "/unsupported" => feed(
            stream,
            r#"
            <link rel="search" type="text/html" href="/unused?q={searchTerms}"/>
            <link rel="search" type="application/atom+xml" href="/{searchTerms}?q=fixed"/>
            <link rel="search" type="application/atom+xml" href="/unused?{searchTerms}=fixed"/>
            <link rel="search" type="application/atom+xml" href="/unused?q={searchTerms}&amp;n={count}"/>
            <link rel="search" type="application/atom+xml" href="/{count}/../unused?q={searchTerms}"/>
            <link rel="search" type="application/atom+xml" href="/unused?q=%7BsearchTerms%7D"/>"#,
        ),
        "/described" => feed(
            stream,
            r#"
            <link rel="search" type="application/opensearchdescription+xml" href="/description"/>"#,
        ),
        "/description" => respond(
            stream,
            "200 OK",
            "",
            b"<!DOCTYPE OpenSearchDescription><OpenSearchDescription/>",
        ),
        "/oversize-description" => feed(
            stream,
            r#"
            <link rel="search" type="application/opensearchdescription+xml" href="/too-large"/>"#,
        ),
        "/too-large" => respond(stream, "200 OK", "", &[b'x'; 1025]),
        "/supported" => feed(
            stream,
            r#"
            <link rel="search" type="application/atom+xml" href="/results?q={searchTerms}"/>"#,
        ),
        "/results?q=tide" => respond(
            stream,
            "200 OK",
            "Content-Type: application/json\r\n",
            b"{}",
        ),
        path => panic!("unexpected search request {path}"),
    });
    let catalog = server.catalog(CatalogLimits {
        feed_bytes: 1024,
        ..CatalogLimits::default()
    });
    let cancel = Cancellation::default();
    for path in [ROOT, "/unsupported"] {
        let page = catalog.page(&server.url(path), &cancel).unwrap();
        assert!(!page.can_search());
        assert!(matches!(
            catalog.search(&page, "tide", &cancel),
            Err(Error::UnsupportedSearch)
        ));
    }
    let page = catalog.page(&server.url("/described"), &cancel).unwrap();
    assert!(matches!(
        catalog.search(&page, "tide", &cancel),
        Err(Error::UnsupportedSearch)
    ));
    let page = catalog
        .page(&server.url("/oversize-description"), &cancel)
        .unwrap();
    assert!(matches!(
        catalog.search(&page, "tide", &cancel),
        Err(Error::TooLarge)
    ));
    let page = catalog.page(&server.url("/supported"), &cancel).unwrap();
    assert!(matches!(
        catalog.search(&page, "tide", &cancel),
        Err(Error::InvalidFeed)
    ));
    for query in [" ", "a\0b"] {
        assert!(matches!(
            catalog.search(&page, query, &cancel),
            Err(Error::InvalidSearchQuery)
        ));
    }
    assert!(matches!(
        catalog.search(&page, &"é".repeat(257), &cancel),
        Err(Error::TooLarge)
    ));
    cancel.cancel();
    assert!(matches!(
        catalog.search(&page, "tide", &cancel),
        Err(Error::Cancelled)
    ));
}

#[test]
fn search_bounds_the_full_resolved_url_after_encoding() {
    let server = Server::fixture(|request, stream| {
        assert_eq!(request.header("authorization"), Some(BASIC));
        let origin = format!("http://{}", request.header("host").unwrap());
        match request.path.as_str() {
            ROOT => {
                let padding = 4096 - origin.len() - "/find?scope=&q=%E6%99%82%E8%A8%88".len();
                feed(
                    stream,
                    &format!(
                        r#"<link rel="search" type="application/atom+xml"
                        href="/find?scope={}&amp;q={{searchTerms}}"/>"#,
                        "a".repeat(padding)
                    ),
                );
            }
            path => {
                assert_eq!(origin.len() + path.len(), 4096);
                assert!(path.ends_with("&q=%E6%99%82%E8%A8%88"));
                feed(stream, "<title>Exact fit</title>");
            }
        }
    });
    let catalog = server.catalog(CatalogLimits::default());
    let cancel = Cancellation::default();
    let page = catalog.start(&cancel).unwrap();
    assert_eq!(
        catalog.search(&page, "時計", &cancel).unwrap().title,
        "Exact fit"
    );
    assert!(matches!(
        catalog.search(&page, "時計x", &cancel),
        Err(Error::InvalidUrl)
    ));
}

#[test]
fn search_keeps_descriptions_results_and_redirects_on_the_catalog_origin() {
    let foreign = Server::fixture(|_, _| panic!("search contacted a different origin"));
    let address = foreign.addr;
    let server = Server::fixture(move |request, stream| {
        assert_eq!(request.header("authorization"), Some(BASIC));
        let external = format!("http://{address}/foreign");
        match request.path.as_str() {
            ROOT => feed(
                stream,
                &format!(
                    r#"
                <link rel="search" type="application/atom+xml" href="{external}?q={{searchTerms}}"/>"#
                ),
            ),
            "/foreign-description" => feed(
                stream,
                &format!(
                    r#"
                <link rel="search" type="application/opensearchdescription+xml" href="{external}"/>"#
                ),
            ),
            "/description-page" => feed(
                stream,
                r#"
                <link rel="search" type="application/opensearchdescription+xml" href="/description"/>"#,
            ),
            "/description" => respond(
                stream,
                "200 OK",
                "",
                format!(
                    r#"
                <OpenSearchDescription xmlns="http://a9.com/-/spec/opensearch/1.1/">
                    <Url type="application/atom+xml" template="{external}?q={{searchTerms}}"/>
                </OpenSearchDescription>"#
                )
                .as_bytes(),
            ),
            "/redirect-page" => feed(
                stream,
                r#"
                <link rel="search" type="application/atom+xml" href="/redirect?q={searchTerms}"/>"#,
            ),
            "/redirect?q=tide" => respond(
                stream,
                "302 Found",
                &format!("Location: {external}\r\n"),
                b"",
            ),
            path => panic!("unexpected search request {path}"),
        }
    });
    let catalog = server.catalog(CatalogLimits::default());
    let cancel = Cancellation::default();
    for path in [
        ROOT,
        "/foreign-description",
        "/description-page",
        "/redirect-page",
    ] {
        let page = catalog.page(&server.url(path), &cancel).unwrap();
        assert!(matches!(
            catalog.search(&page, "tide", &cancel),
            Err(Error::Origin)
        ));
    }
}

#[test]
fn catalog_redirects_keep_same_origin_and_resolve_links_against_final_url() {
    let server = Server::fixture(|request, stream| {
        assert_eq!(request.header("authorization"), Some(BASIC));
        match request.path.as_str() {
            ROOT => respond(stream, "302 Found", "Location: /feeds/root\r\n", b""),
            "/feeds/root" => feed(stream, r#"<link rel="next" xml:base="v1/" href="next"/>"#),
            _ => panic!("unexpected fixture path"),
        }
    });
    let page = server
        .catalog(CatalogLimits::default())
        .start(&Cancellation::default())
        .unwrap();
    assert_eq!(page.next, Some(server.url("/feeds/v1/next")));
}

#[test]
fn cross_origin_downloads_drop_auth_and_never_restore_it_on_the_return_hop() {
    let intermediate = Server::fixture(|request, stream| {
        assert!(request.header("authorization").is_none());
        let address = request.path.strip_prefix("/bounce/").unwrap();
        respond(
            stream,
            "307 Temporary Redirect",
            &format!("Location: http://{address}/public\r\n"),
            b"",
        );
    });
    let peer = intermediate.addr;
    let server = Server::fixture(move |request, stream| match request.path.as_str() {
        ROOT => {
            assert_eq!(request.header("authorization"), Some(BASIC));
            respond(
                stream,
                "302 Found",
                &format!("Location: http://{peer}/blocked\r\n"),
                b"",
            );
        }
        "/private" => {
            assert_eq!(request.header("authorization"), Some(BASIC));
            let sender = request.header("host").unwrap();
            respond(
                stream,
                "302 Found",
                &format!("Location: http://{peer}/bounce/{sender}\r\n"),
                b"",
            );
        }
        "/public" => {
            assert!(request.header("authorization").is_none());
            respond(stream, "200 OK", "", EPUB);
        }
        _ => panic!("unexpected fixture path"),
    });
    let catalog = server.catalog(CatalogLimits::default());
    let cancel = Cancellation::default();
    assert!(matches!(catalog.start(&cancel), Err(Error::Origin)));
    let dir = tempdir().unwrap();
    let path = catalog
        .import(&server.url("/private"), dir.path(), "Public.epub", &cancel)
        .unwrap();
    assert_eq!(fs::read(path).unwrap(), EPUB);
}

#[test]
fn generic_exchange_preserves_status_headers_and_body_without_replaying() {
    let server = Server::fixture(|request, stream| {
        assert_eq!(request.path, "/sync/progress");
        assert_eq!(request.method, "PUT");
        assert_eq!(request.header("x-auth-key"), Some("fixture-key"));
        assert_eq!(request.body, br#"{"progress":"fixture"}"#);
        respond(
            stream,
            "307 Temporary Redirect",
            "Location: /wrong\r\nX-Fixture: yes\r\n",
            b"response",
        );
    });
    let make_request = || {
        Request::put(server.url("/sync/progress").as_str())
            .header("X-Auth-Key", "fixture-key")
            .body(br#"{"progress":"fixture"}"#.to_vec())
            .unwrap()
    };
    let cancel = Cancellation::default();
    let client = Client::default();
    let response = client.send(make_request(), Limits::SYNC, &cancel).unwrap();
    assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(response.headers()["location"], "/wrong");
    assert_eq!(response.headers()["x-fixture"], "yes");
    assert_eq!(response.body(), b"response");

    let limits = Limits {
        request_bytes: 0,
        ..Limits::SYNC
    };
    assert!(matches!(
        client.send(make_request(), limits, &cancel),
        Err(Error::TooLarge)
    ));
    for url in [
        "http://192.0.2.1/catalog",
        "https://secret:fixture@example.invalid/",
    ] {
        let request = Request::get(url).body(Vec::new()).unwrap();
        assert!(matches!(
            client.send(request, Limits::SYNC, &cancel),
            Err(Error::InvalidUrl)
        ));
    }
}

#[test]
fn rejects_denial_bad_feeds_oversize_and_redirect_cycles() {
    let server = Server::fixture(|request, stream| match request.path.as_str() {
        ROOT => respond(stream, "401 Unauthorized", "", b"denied"),
        "/forbidden" => respond(stream, "403 Forbidden", "", b"denied"),
        "/missing" => respond(stream, "404 Not Found", "", b"missing"),
        "/xml" => respond(
            stream,
            "200 OK",
            "",
            b"<!DOCTYPE feed [<!ENTITY x 'bad'>]><feed>&x;</feed>",
        ),
        "/large" => respond(stream, "200 OK", "", &[b'x'; 1025]),
        "/chunked" => {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n401\r\n"
            )
            .unwrap();
            stream.write_all(&[b'x'; 1025]).unwrap();
            let _ = stream.write_all(b"\r\n0\r\n\r\n");
        }
        "/cycle" => respond(
            stream,
            "308 Permanent Redirect",
            "Location: /cycle\r\n",
            b"",
        ),
        _ => panic!("unexpected fixture path"),
    });
    let limits = CatalogLimits {
        feed_bytes: 1024,
        ..CatalogLimits::default()
    };
    let catalog = server.catalog(limits);
    let cancel = Cancellation::default();
    assert!(matches!(
        catalog.start(&cancel),
        Err(Error::AccessDenied(StatusCode::UNAUTHORIZED))
    ));
    let get = |path| catalog.page(&server.url(path), &cancel);
    assert!(matches!(
        get("/forbidden"),
        Err(Error::AccessDenied(StatusCode::FORBIDDEN))
    ));
    assert!(matches!(
        get("/missing"),
        Err(Error::Status(StatusCode::NOT_FOUND))
    ));
    assert!(matches!(get("/xml"), Err(Error::InvalidFeed)));
    assert!(matches!(get("/large"), Err(Error::TooLarge)));
    assert!(matches!(get("/chunked"), Err(Error::TooLarge)));
    assert!(matches!(get("/cycle"), Err(Error::Redirect)));
}

#[test]
fn reports_an_unavailable_catalog_route() {
    // Binding port zero assigns an ephemeral port. No fixture can listen
    // on zero itself, even while other tests open loopback listeners.
    let url = Url::parse(&format!("http://127.0.0.1:0{ROOT}")).unwrap();
    let catalog = Catalog::new(Client::default(), url, None, CatalogLimits::default()).unwrap();
    let error = catalog.start(&Cancellation::default()).err();
    assert!(
        matches!(error, Some(Error::Unavailable)),
        "expected an unavailable route, got {error:?}"
    );
}

#[test]
fn chunked_feed_requires_a_complete_transfer_even_when_the_xml_is_valid() {
    const XML: &str = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Tide 🌊</title></feed>"#;
    let server = Server::fixture(|request, stream| {
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let split = XML.find('🌊').unwrap() + 1;
        for chunk in [&XML.as_bytes()[..split], &XML.as_bytes()[split..]] {
            write!(stream, "{:x}\r\n", chunk.len()).unwrap();
            stream.write_all(chunk).unwrap();
            stream.write_all(b"\r\n").unwrap();
        }
        match request.path.as_str() {
            "/interrupted" => (), // Peer closes before the terminating chunk.
            "/extra" => {
                let _ = stream.write_all(b"1\r\n \r\n0\r\n\r\n");
            }
            "/complete" => stream.write_all(b"0\r\n\r\n").unwrap(),
            _ => panic!("unexpected fixture path"),
        }
    });
    let catalog = server.catalog(CatalogLimits {
        feed_bytes: XML.len(),
        ..CatalogLimits::default()
    });
    let cancel = Cancellation::default();
    let page = |path| catalog.page(&server.url(path), &cancel);
    assert!(matches!(page("/interrupted"), Err(Error::Http)));
    assert!(matches!(page("/extra"), Err(Error::TooLarge)));
    assert_eq!(page("/complete").unwrap().title, "Tide 🌊");
}

#[test]
fn successful_connection_with_stalled_body_times_out_and_cleans_up() {
    let server = Server::fixture(|_, stream| {
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
            EPUB.len()
        )
        .unwrap();
        stream.write_all(&EPUB[..128]).unwrap();
        thread::sleep(Duration::from_millis(450));
    });
    let limits = CatalogLimits {
        import_timeout: Duration::from_millis(150),
        ..CatalogLimits::default()
    };
    let directory = tempdir().unwrap();
    let result = server.catalog(limits).import(
        &server.url("/slow"),
        directory.path(),
        "Stalled.epub",
        &Cancellation::default(),
    );
    assert!(matches!(result, Err(Error::Timeout)));
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn cancellation_during_a_stream_never_exposes_a_partial_book() {
    for target in [ImportTarget::Desktop, ImportTarget::Device] {
        interrupt_import(target);
    }
}

// Wait for bytes on disk rather than assuming a socket write has already
// reached the importer. The server holds the rest of the body until released.
fn wait_for_part(directory: &Path, expected: &[u8]) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|ext| ext == "part")
                && path.metadata().unwrap().len() >= expected.len() as u64
            {
                assert_eq!(fs::read(path).unwrap(), expected);
                return;
            }
        }
        assert!(
            Instant::now() < deadline,
            "download never staged the expected bytes"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn interrupt_import(target: ImportTarget) {
    let (release, continue_transfer) = std::sync::mpsc::channel();
    let server = Server::fixture(move |request, stream| {
        assert_eq!(request.path, "/slow");
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
            EPUB.len()
        )
        .unwrap();
        stream.write_all(&EPUB[..128]).unwrap();
        continue_transfer
            .recv_timeout(Duration::from_secs(8))
            .unwrap();
        let _ = stream.write_all(&EPUB[128..]);
    });
    let directory = tempdir().unwrap();
    let cancel = Cancellation::default();
    thread::scope(|scope| {
        let publisher = scope.spawn(|| {
            server.catalog(CatalogLimits::default()).import_for(
                target,
                &server.url("/slow"),
                directory.path(),
                "Interrupted.epub",
                &cancel,
            )
        });
        wait_for_part(directory.path(), &EPUB[..128]);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
        cancel.cancel();
        release.send(()).unwrap();
        assert!(matches!(publisher.join().unwrap(), Err(Error::Cancelled)));
    });
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn downloads_fail_closed_for_unsafe_names_bad_epubs_and_truncated_responses() {
    let server = Server::fixture(|request, stream| match request.path.as_str() {
        "/broken" => respond(stream, "200 OK", "", b"not a zip file"),
        "/truncated" => {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                EPUB.len() + 1
            )
            .unwrap();
            stream.write_all(EPUB).unwrap();
        }
        "/partial" => respond(stream, "206 Partial Content", "", EPUB),
        "/large" => respond(stream, "200 OK", "", EPUB),
        _ => panic!("unexpected fixture path"),
    });
    let directory = tempdir().unwrap();
    let catalog = server.catalog(CatalogLimits::default());
    let cancel = Cancellation::default();
    let import = |path, name| catalog.import(&server.url(path), directory.path(), name, &cancel);
    for name in [
        "../escape.epub",
        "sub/escape.epub",
        "sub\\escape.epub",
        "/abs.epub",
        "C:drive.epub",
        "NUL.epub",
        ".hidden.epub",
        "bad.txt",
    ] {
        assert!(matches!(
            import("/must-not-connect", name),
            Err(Error::UnsafeName)
        ));
    }
    assert!(matches!(
        import("/broken", "Bad.epub"),
        Err(Error::InvalidEpub)
    ));
    assert!(matches!(import("/truncated", "Bad.epub"), Err(Error::Http)));
    assert!(matches!(
        import("/partial", "Bad.epub"),
        Err(Error::Status(StatusCode::PARTIAL_CONTENT))
    ));
    let small_catalog = server.catalog(CatalogLimits {
        epub_bytes: 1024,
        ..CatalogLimits::default()
    });
    assert!(matches!(
        small_catalog.import(
            &server.url("/large"),
            directory.path(),
            "Too Large.epub",
            &cancel
        ),
        Err(Error::TooLarge)
    ));
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);

    let existing = directory.path().join("Existing.epub");
    fs::write(&existing, b"keep").unwrap();
    assert!(
        matches!(import("/must-not-connect", "Existing.epub"), Err(Error::Io(error)) if error.kind() == io::ErrorKind::AlreadyExists)
    );
    assert_eq!(fs::read(existing).unwrap(), b"keep");
    #[cfg(unix)]
    {
        let missing = directory.path().join("Missing.epub");
        std::os::unix::fs::symlink(&missing, directory.path().join("Link.epub")).unwrap();
        assert!(
            matches!(import("/must-not-connect", "Link.epub"), Err(Error::Io(error)) if error.kind() == io::ErrorKind::AlreadyExists)
        );
        assert!(!missing.exists());
    }
}

// Exercise the two independently maintained protocol boundaries together.
// This adapter is test-only and the mock service listens exclusively on loopback.
#[test]
fn bookorbit_review_rechecks_before_pushing_over_desktop_http() {
    use sinopia_kosync as sync;
    use std::{io::Cursor, sync::atomic::AtomicUsize};
    struct Loopback(Client);
    impl sync::Sender for Loopback {
        fn send(&mut self, req: sync::Request) -> Result<sync::Response, sync::TransportError> {
            let mut builder = Request::builder().method(req.method).uri(req.url);
            for (name, value) in req.headers {
                builder = builder.header(name, value);
            }
            let limits = Limits {
                request_bytes: sync::BODY_LIMIT,
                response_bytes: sync::BODY_LIMIT,
                ..Limits::SYNC
            };
            let response = self
                .0
                .send(
                    builder.body(req.body).unwrap(),
                    limits,
                    &Cancellation::default(),
                )
                .unwrap();
            Ok(sync::Response {
                status: response.status().as_u16(),
                headers: response
                    .headers()
                    .iter()
                    .map(|(name, value)| (name.to_string(), value.to_str().unwrap().to_owned()))
                    .collect(),
                body: response.into_body(),
            })
        }
    }

    let document = sync::Document::fingerprint(Cursor::new(EPUB)).unwrap();
    let digest = document.digest().to_owned();
    let pointer = "/body/DocFragment[2]/body/p[1]/em/text().0";
    let requests = Arc::new(AtomicUsize::new(0));
    let counter = requests.clone();
    let server = Server::fixture(move |req, stream| {
        assert_eq!(req.header("x-auth-user"), Some("reader"));
        assert!(req.header("x-auth-key").is_some());
        assert!(req.header("authorization").is_none());
        let reply = match counter.fetch_add(1, Ordering::SeqCst) {
            0 | 1 => {
                assert_eq!(req.method, "GET");
                assert_eq!(
                    req.path,
                    format!("/api/v1/koreader/syncs/progress/{digest}")
                );
                "{}".to_owned()
            }
            2 => {
                assert_eq!(req.method, "PUT");
                assert_eq!(req.path, "/api/v1/koreader/syncs/progress");
                let body = std::str::from_utf8(&req.body).unwrap();
                assert!(body.contains(pointer) && body.contains(&digest));
                format!(r#"{{"document":"{digest}","timestamp":100}}"#)
            }
            _ => panic!("unexpected retry"),
        };
        respond(
            stream,
            "200 OK",
            "Content-Type: application/json\r\n",
            reply.as_bytes(),
        );
    });
    let mut client = sync::Client::loopback(
        Loopback(Client::default()),
        server.addr.port(),
        sync::Service::BookOrbit,
        "reader",
        "fixture",
        "Sinopia",
        "test",
    )
    .unwrap();
    let position = sinopia_core::ReadingPosition {
        chapter: Some(0),
        byte_offset: 54,
    };
    let book = sinopia_core::Publication::open(EPUB).unwrap();
    let local = sync::Local {
        document: document.clone(),
        position,
        whole_book_fraction: sync::whole_book_fraction(&book, position).unwrap(),
        modified: 100,
    };
    let map = sync::Passages {
        document,
        entries: vec![sync::Passage {
            position,
            pointer: pointer.into(),
            text: "sea went missing".into(),
            evidence: sync::Evidence::Synthetic,
        }],
    };
    let preview = client.pull(&local, &map).unwrap();
    assert_eq!(preview.relation(), sync::Relation::Empty);
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert_eq!(
        preview.decide(&local, sync::Decision::PushLocal).unwrap(),
        sync::Outcome::Acknowledged { timestamp: 100 }
    );
    assert_eq!(requests.load(Ordering::SeqCst), 3);
}

#[test]
fn tailscale_catalog_commands_reject_non_serve_origins_before_authentication() {
    let directory = tempdir().unwrap();
    for mode in ["--tailscale-opds", "--tailscale-device"] {
        for endpoint in [
            "http://127.0.0.1:8080/opds.xml",
            "https://100.64.0.1/opds.xml",
            "https://catalog.example.invalid/opds.xml",
            "https://books.tail.ts.net.invalid/opds.xml",
            "https://@books.tail.ts.net/opds.xml",
            "https://user:secret@books.tail.ts.net/opds.xml",
            "https://%62ooks.tail.ts.net/opds.xml",
            "https://books.tail.ts.net/opds.xml#secret",
            "https:///books.tail.ts.net/opds.xml",
            "https://books.tail.ts.net\\@other.invalid/opds.xml",
        ] {
            // A deliberately incomplete credential pair would fail if we got
            // as far as loading the OPDS credentials. No DNS lookup is needed.
            let result = Command::new(env!("CARGO_BIN_EXE_sinopia"))
                .args([mode, endpoint])
                .arg(directory.path())
                .env("SINOPIA_OPDS_USER", "private-user")
                .env_remove("SINOPIA_OPDS_PASSWORD")
                .output()
                .unwrap();
            assert!(!result.status.success());
            let error = String::from_utf8(result.stderr).unwrap();
            assert!(error.contains("Tailscale HTTPS"), "{error}");
            assert!(!error.contains(endpoint) && !error.contains("private-user"));
        }
        // A valid origin reaches credential validation without doing I/O.
        let accepted = Command::new(env!("CARGO_BIN_EXE_sinopia"))
            .args([mode, "https://books.example.ts.net/opds.xml"])
            .arg(directory.path())
            .env("SINOPIA_OPDS_USER", "private-user")
            .env_remove("SINOPIA_OPDS_PASSWORD")
            .output()
            .unwrap();
        assert!(!accepted.status.success());
        let error = String::from_utf8(accepted.stderr).unwrap();
        assert!(error.contains("set both SINOPIA_OPDS_USER"), "{error}");
        assert!(!error.contains("private-user"));
    }
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}
