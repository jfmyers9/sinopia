//! BookOrbit on loopback, followed by a disconnected X4 boot from a marked
//! virtual card. Use the real catalog, including its OPDS search template,
//! transfer policy, body framing and origin pin. No firmware networking.
#![cfg(feature = "networking")]

use sinopia::networking::{
    Cancellation, Client, Error, Url,
    opds::{Catalog, CatalogLimits, ImportTarget},
};
use sinopia_core::{Display, Frame, Input};
use sinopia_esp32::{
    checksum,
    sdcard::{Shelf, import::stage},
    waveshare::Button::{Middle, Page},
    x4::{App, Event::Button, SHELF_LABELS},
};
use sinopia_reader::Limits;
use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use tempfile::{TempDir, tempdir};

const EPUB: &[u8] = include_bytes!("fixtures/the-tide-clock.epub");
const MAX_BOOK: usize = 64 * 1024;
const START: &str = "/api/v1/opds";
const SEARCH: &str = "/api/v1/search?q=Tide+%26+Clock";
const TIMEOUT: Duration = Duration::from_secs(5);

fn card() -> TempDir {
    let root = tempdir().unwrap();
    fs::create_dir(root.path().join("Books")).unwrap();
    fs::write(root.path().join("SINOPIA.TST"), b"sinopia-x4-test\n").unwrap();
    root
}

// Keep the desktop download outside the card. Stream the completed file
// through the X4 validator before publishing under its local BookId.
fn acquire(root: &Path, start: Url, cancel: &Cancellation) -> Result<PathBuf, Error> {
    let catalog = Catalog::new(
        Client::same_origin(&start)?,
        start,
        None,
        CatalogLimits {
            feed_bytes: 4096,
            epub_bytes: MAX_BOOK,
            feed_timeout: TIMEOUT,
            import_timeout: TIMEOUT,
        },
    )?;
    let feed = catalog.start(cancel)?;
    let results = catalog.search(&feed, " Tide & Clock ", cancel)?;
    let book = results
        .entries
        .iter()
        .find(|entry| entry.title == "The Tide Clock" && entry.authors == ["Sinopia"])
        .ok_or(Error::InvalidFeed)?;
    let [link] = book.epubs.as_slice() else {
        return Err(Error::InvalidFeed);
    };
    let scratch = tempdir()?;
    let path = catalog.import_for(
        ImportTarget::Device,
        &link.url,
        scratch.path(),
        "download.epub",
        cancel,
    )?;
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    Ok(stage(root, file, Some(len), MAX_BOOK, || {
        cancel.check().is_err()
    })?)
}

enum Reply<'a> {
    Atom(&'a str),
    Redirect(&'a str),
    Book(&'a [u8]),
}

// A finite script verifies the exact GETs, including the expanded query
// and xml:base resolution. Close every socket before the card is reopened.
fn trial(root: &Path, href: &str, downloads: &[(&str, Reply<'_>)]) -> Result<PathBuf, Error> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let start = Url::parse(&format!("http://{}{START}", listener.local_addr().unwrap())).unwrap();
    let feed = r#"<feed xmlns="http://www.w3.org/2005/Atom">
        <title>BookOrbit</title>
        <link rel="search" type="application/atom+xml" href="search?q={searchTerms}"/>
    </feed>"#;
    let results = format!(
        r#"<feed xmlns="http://www.w3.org/2005/Atom" xml:base="/library/">
        <entry><title>Other</title></entry>
        <entry><title>The Tide Clock</title><author><name>Sinopia</name></author>
            <link rel="alternate" type="application/epub+zip" href="/not-an-acquisition"/>
            <link rel="http://opds-spec.org/acquisition" type="application/pdf" href="/preview"/>
            <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="{href}"/>
        </entry></feed>"#
    );
    let catalog = [(START, Reply::Atom(feed)), (SEARCH, Reply::Atom(&results))];
    thread::scope(|scope| {
        scope.spawn(|| {
            for (path, reply) in catalog.iter().chain(downloads) {
                serve(&listener, path, reply);
            }
        });
        acquire(root, start, &Cancellation::default())
    })
}

fn serve(listener: &TcpListener, path: &str, reply: &Reply<'_>) {
    let deadline = Instant::now() + TIMEOUT;
    let mut socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(e) => panic!("expected GET {path}: {e}"),
        }
    };
    socket.set_nonblocking(false).unwrap();
    socket.set_read_timeout(Some(TIMEOUT)).unwrap();
    socket.set_write_timeout(Some(TIMEOUT)).unwrap();
    let mut lines = BufReader::new((&socket).take(8192)).lines();
    assert_eq!(
        lines.next().unwrap().unwrap(),
        format!("GET {path} HTTP/1.1")
    );
    for line in lines {
        let line = line.unwrap();
        if line.is_empty() {
            break;
        }
        assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
    }
    let (media, bytes, declared) = match reply {
        Reply::Redirect(location) => {
            write!(socket, "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            return;
        }
        Reply::Atom(xml) => ("application/atom+xml", xml.as_bytes(), xml.len()),
        Reply::Book(bytes) => ("application/epub+zip", *bytes, EPUB.len()),
    };
    write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: {media}\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n").unwrap();
    socket.write_all(bytes).unwrap();
}

struct Panel;
impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(frame.pixels().len(), 48_000);
        assert!(frame.pixels().iter().any(|&b| b != 255));
        Ok(())
    }
}

fn boot(root: &Path) -> App<'_> {
    let mut app = App::open(root, Limits::embedded().frame(480, 800).unwrap()).unwrap();
    app.start(&mut Panel).unwrap();
    app
}

#[test]
fn short_acquisition_leaves_no_book_then_retry_opens_and_resumes_offline() {
    let card = card();
    let root = card.path();
    let books = root.join("Books");
    let short = trial(
        root,
        "clock",
        &[("/library/clock", Reply::Book(&EPUB[..EPUB.len() / 2]))],
    );
    assert!(matches!(short, Err(Error::Http)), "{short:?}");
    assert_eq!(fs::read_dir(&books).unwrap().count(), 0);
    assert!(boot(root).session().shelf().unwrap().books().is_empty());
    assert!(!root.join("Sinopia").exists());

    let path = trial(
        root,
        "clock",
        &[
            ("/library/clock", Reply::Redirect("/clock.epub")),
            ("/clock.epub", Reply::Book(EPUB)),
        ],
    )
    .unwrap();
    assert_eq!(fs::read(&path).unwrap(), EPUB);
    assert_eq!(fs::read_dir(&books).unwrap().count(), 1);
    assert!(!root.join("Sinopia").exists());
    let mut app = boot(root);
    let book = app.session().shelf().unwrap().selected().unwrap();
    assert_eq!(book.title, "The Tide Clock");
    let id = book.id.unwrap();
    assert_eq!(path, books.join(format!("{id}.epub")));
    for button in [Middle, Page(Input::Next)] {
        app.step(&mut Panel, Button(button), &SHELF_LABELS).unwrap();
    }
    let anchor = app.session().displayed().unwrap();
    assert_eq!(anchor.chapter, Some(1));
    let pixels = checksum(app.frame());
    drop(app);
    let app = boot(root);
    assert_eq!(app.session().reader().book_id(), id);
    assert_eq!(app.session().displayed(), Some(anchor));
    assert!(
        app.session()
            .reader()
            .page_text()
            .starts_with("The Green Buoy")
    );
    assert_eq!(checksum(app.frame()), pixels);
}

#[test]
fn a_foreign_acquisition_or_redirect_never_contacts_the_other_port() {
    let card = card();
    let root = card.path();
    let books = root.join("Books");
    fs::write(books.join("local.epub"), EPUB).unwrap();
    let foreign = TcpListener::bind("127.0.0.1:0").unwrap();
    foreign.set_nonblocking(true).unwrap();
    let url = format!("http://{}/forbidden", foreign.local_addr().unwrap());
    for result in [
        trial(root, &url, &[]),
        trial(root, "clock", &[("/library/clock", Reply::Redirect(&url))]),
    ] {
        assert!(matches!(result, Err(Error::Origin)), "{result:?}");
        assert_eq!(
            foreign.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(fs::read_dir(&books).unwrap().count(), 1);
        assert_eq!(fs::read(books.join("local.epub")).unwrap(), EPUB);
        assert_eq!(Shelf::open(&books, None).unwrap().books().len(), 1);
        assert!(!root.join("Sinopia").exists());
    }
}
