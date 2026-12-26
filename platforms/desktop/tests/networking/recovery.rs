//! Exercise publication through both filesystem readers. The card and the
//! HTTP peer are disposable. Neither adapter sees the transport or its result.
use super::{
    Cancellation, CatalogLimits, EPUB, Error, ImportTarget, ROOT, Server, device_fixture, feed,
    respond, wait_for_part,
};
use sinopia_core::{
    BookId, Display, Frame, Input, PixelFormat, ReadingPosition,
    controls::{
        Change,
        Command::{Down, Right, Select},
    },
};
use sinopia_esp32::{
    sdcard::Session,
    waveshare::{Button, framebuffer, render_screen},
};
use sinopia_kindle::{PW5, filesystem::Library};
use sinopia_reader::Limits;
use sinopia_storage::library::EpubShelf;
use std::{
    convert::Infallible,
    fs,
    io::{ErrorKind, Write},
    path::Path,
    sync::mpsc,
    thread,
    time::Duration,
};

const CURRENT: &str = "Clock.epub";
const INCOMING: &str = "Lantern.epub";
// The first turn at PW5 defaults starts the second linear XHTML item.
const SAVED: ReadingPosition = ReadingPosition {
    chapter: Some(1),
    byte_offset: 0,
};
const OPENING: ReadingPosition = ReadingPosition {
    chapter: Some(0),
    byte_offset: 0,
};

struct Panel;

impl Display for Panel {
    type Error = Infallible;
    fn present(&mut self, frame: &Frame) -> Result<(), Infallible> {
        assert!(frame.pixels().iter().any(|&byte| byte != 255));
        Ok(())
    }
}

fn kindle_limits() -> Limits {
    Limits {
        format: PixelFormat::Gray8,
        frame_bytes: usize::from(PW5.width) * usize::from(PW5.height),
        ..Limits::embedded()
    }
}

fn prepare(root: &Path) -> BookId {
    let books = root.join("Books");
    fs::create_dir(&books).unwrap();
    fs::write(books.join(CURRENT), EPUB).unwrap();
    let mut library = Library::open(&books, &root.join("Sinopia")).unwrap();
    let id = library.shelf().selected().unwrap().id.unwrap();
    let position = library
        .run(
            PW5,
            sinopia_fonts::SERIF,
            &kindle_limits(),
            &mut Panel,
            [Select, Right],
        )
        .unwrap();
    assert_eq!(position, Some(SAVED));
    id
}

fn check_original(root: &Path, id: BookId) {
    assert_eq!(fs::read(root.join("Books").join(CURRENT)).unwrap(), EPUB);
    let state = root.join("Sinopia");
    let record = state.join(format!("{id}.position"));
    assert_eq!(fs::read(&record).unwrap(), b"2:1:0");
    assert!(!record.with_extension("bak").exists());
    assert!(!record.with_extension("new").exists());
    // Discovery and opening the retry must not create a phantom turn.
    let positions = fs::read_dir(state)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "position"));
    assert!(positions.eq([record]));
}

fn check_shelf<const N: usize>(shelf: &EpubShelf<N>, books: &Path, id: BookId, published: bool) {
    assert!(!shelf.has_next_page());
    assert_eq!(shelf.books().len(), if published { 2 } else { 1 });
    let current = shelf.selected().unwrap();
    assert_eq!(current.title, "The Tide Clock");
    assert_eq!(current.id, Some(id));
    assert_eq!(current.locations, [books.join(CURRENT)]);
    if published {
        let other = &shelf.books()[1 - shelf.focus()];
        assert_eq!(other.title, "The Lantern");
        assert_ne!(other.id.unwrap(), id);
        assert_eq!(other.locations, [books.join(INCOMING)]);
    }
}

// Restart each adapter from files at every checkpoint. Verify the old
// passage independently of the OPDS result and of the other reader.
fn reopen(root: &Path, id: BookId, published: bool) {
    let books = root.join("Books");
    check_original(root, id);
    let mut frame = framebuffer().unwrap();
    let mut sd = Session::open(Some(root), &frame, |_| {}).unwrap();
    assert_eq!(sd.path().unwrap(), books.join(CURRENT));
    assert_eq!(sd.screen().anchor(), SAVED);
    assert!(sd.reader().page_text().starts_with("The Green Buoy"));
    render_screen(sd.screen(), &mut frame).unwrap();
    Panel.present(&frame).unwrap();
    sd.presented();
    assert_eq!(sd.tools().totals().turns, 1);
    assert_eq!(
        sd.press(&mut frame, &mut Panel, Button::HoldMiddle)
            .unwrap(),
        Change::Opened
    );
    let shelf = sd.shelf().unwrap();
    check_shelf(shelf, &books, id, published);
    if published {
        // SD directory order varies by filesystem. Move off the current row.
        let direction = if shelf.focus() == 0 {
            Input::Next
        } else {
            Input::Previous
        };
        sd.press(&mut frame, &mut Panel, Button::Page(direction))
            .unwrap();
        sd.press(&mut frame, &mut Panel, Button::Middle).unwrap();
        assert_eq!(sd.path().unwrap(), books.join(INCOMING));
        assert_eq!(sd.screen().anchor(), OPENING);
        assert!(
            sd.reader()
                .page_text()
                .starts_with("The lantern lit the jetty.")
        );
        assert_eq!(sd.tools().totals().turns, 0);
    }
    drop(sd);

    let mut kindle = Library::open(&books, &root.join("Sinopia")).unwrap();
    check_shelf(kindle.shelf(), &books, id, published);
    let (keys, expected) = if published {
        (&[Down, Select][..], OPENING)
    } else {
        (&[Select][..], SAVED)
    };
    let anchor = kindle
        .run(
            PW5,
            sinopia_fonts::SERIF,
            &kindle_limits(),
            &mut Panel,
            keys.iter().copied(),
        )
        .unwrap();
    assert_eq!(anchor, Some(expected));
    check_original(root, id);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Transfer {
    Cancel,
    ShortBody,
    MissingFinalChunk,
    CutArchive,
    Complete,
}

fn fixture(
    body: Vec<u8>,
    attempts: mpsc::Receiver<Transfer>,
    resume: mpsc::Receiver<()>,
) -> Server {
    Server::fixture(move |request, stream| {
        if request.path == ROOT {
            feed(
                stream,
                r#"<title>Shelf</title><entry><title>The Lantern</title>
                <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/book"/>
                </entry>"#,
            );
            return;
        }
        assert_eq!(request.path, "/book");
        let half = body.len() / 2;
        match attempts.try_recv().expect("unexpected acquisition") {
            mode @ (Transfer::Cancel | Transfer::ShortBody) => {
                // First pause halfway for cancellation. Then send a readable
                // ZIP but close one byte short of the advertised HTTP length.
                let (sent, declared) = if mode == Transfer::Cancel {
                    (half, body.len())
                } else {
                    (body.len(), body.len() + 1)
                };
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                stream.write_all(&body[..sent]).unwrap();
                resume.recv_timeout(Duration::from_secs(10)).unwrap();
                if mode == Transfer::Cancel {
                    let _ = stream.write_all(&body[half..]);
                }
            }
            Transfer::MissingFinalChunk => {
                // All ZIP bytes arrive, but the zero-length chunk never does.
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n",
                    body.len()
                ).unwrap();
                stream.write_all(&body).unwrap();
                stream.write_all(b"\r\n").unwrap();
            }
            // A clean HTTP EOF can also carry an incomplete archive.
            Transfer::CutArchive => respond(stream, "200 OK", "", &body[..half]),
            Transfer::Complete => respond(stream, "200 OK", "", &body),
        }
    })
}

#[test]
fn interrupted_device_import_stays_off_both_shelves_until_same_path_retry_succeeds() {
    let card = tempfile::tempdir().unwrap();
    let root = card.path();
    let id = prepare(root);
    let books = root.join("Books");
    let book = books.join(INCOMING);
    let bytes = device_fixture("retry");
    let (release, resume) = mpsc::channel();
    let (send, attempts) = mpsc::channel();
    let server = fixture(bytes.clone(), attempts, resume);
    let catalog = server.catalog(CatalogLimits::default());
    let cancel = Cancellation::default();
    let page = catalog.start(&cancel).unwrap();
    let url = &page.entries[0].epubs[0].url;
    // The fixture accepts only explicitly queued acquisitions. Colliding
    // with a real saved book must stop before a download is requested.
    assert!(matches!(
        catalog.import_for(ImportTarget::Device, url, &books, CURRENT, &cancel),
        Err(Error::Io(error)) if error.kind() == ErrorKind::AlreadyExists
    ));
    check_original(root, id);
    let import = |mode, cancel: &Cancellation| {
        send.send(mode).unwrap();
        catalog.import_for(ImportTarget::Device, url, &books, INCOMING, cancel)
    };
    for (mode, prefix) in [
        (Transfer::Cancel, &bytes[..bytes.len() / 2]),
        (Transfer::ShortBody, bytes.as_slice()),
    ] {
        let cancel = Cancellation::default();
        thread::scope(|scope| {
            let worker = scope.spawn(|| import(mode, &cancel));
            wait_for_part(&books, prefix);
            assert!(!book.exists());
            reopen(root, id, false);
            if mode == Transfer::Cancel {
                cancel.cancel();
            }
            release.send(()).unwrap();
            let result = worker.join().unwrap();
            if mode == Transfer::Cancel {
                assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
            } else {
                assert!(matches!(result, Err(Error::Http)), "{result:?}");
            }
        });
        assert_eq!(fs::read_dir(&books).unwrap().count(), 1);
        reopen(root, id, false);
    }
    let chunked = import(Transfer::MissingFinalChunk, &cancel);
    assert!(matches!(chunked, Err(Error::Http)), "{chunked:?}");
    assert_eq!(fs::read_dir(&books).unwrap().count(), 1);
    reopen(root, id, false);

    assert!(matches!(
        import(Transfer::CutArchive, &cancel),
        Err(Error::DeviceIncompatible)
    ));
    assert_eq!(fs::read_dir(&books).unwrap().count(), 1);
    reopen(root, id, false);

    assert_eq!(
        import(Transfer::Complete, &cancel).unwrap(),
        books.canonicalize().unwrap().join(INCOMING)
    );
    drop(server);
    assert_eq!(fs::read_dir(&books).unwrap().count(), 2);
    assert_eq!(fs::read(book).unwrap(), bytes);
    reopen(root, id, true);
}
