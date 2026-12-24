//! On-demand sender. Interrupt the second GET even when a complete JSON
//! object fits in its first chunk. A partial transfer must never confirm it.
use super::{
    Card, Error, Event, FileProgressStore, Mount, Panel, ProgressStore, REMOTE, RestoreError,
    SAVED, SHELF_LABELS, Sender, Service, TARGET, boot, check_restart, confirm, limits, record,
    save_second_book, snapshot,
};
use sinopia_kosync::{Client, Request, Response, TransportError};
use std::{
    cell::Cell,
    fs::{self, File},
    io::{self, Read},
};

const CAP: usize = 768;

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    Short,
    Timeout,
    Oversized,
    Cancel,
    None,
}

struct Transfer<'a> {
    fault: Fault,
    gets: usize,
    cancelled: &'a Cell<bool>,
}

struct Body<'a> {
    bytes: &'a [u8],
    fault: Fault,
    cancelled: &'a Cell<bool>,
}

impl Read for Body<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        assert!(buf.len() <= 512);
        assert!(!self.cancelled.get());
        if self.bytes.is_empty() && self.fault == Fault::Timeout {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let n = self.bytes.read(buf)?;
        self.cancelled.set(self.fault == Fault::Cancel);
        Ok(n)
    }
}

impl Sender for &mut Transfer<'_> {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        assert_eq!(request.method, "GET");
        self.gets += 1;
        let fault = match self.gets {
            1 => Fault::None,
            2 => self.fault,
            _ => panic!("unrequested retry"),
        };
        let mut bytes = record(REMOTE, 110)?.body;
        assert!(bytes.len() < 512);
        let length = match fault {
            Fault::Short => Some(bytes.len() as u64 + 1),
            Fault::Oversized => {
                bytes.resize(CAP + 1, b' ');
                None
            }
            Fault::Timeout => None,
            Fault::Cancel | Fault::None => Some(bytes.len() as u64),
        };
        let body = Body {
            bytes: &bytes,
            fault,
            cancelled: self.cancelled,
        };
        Response::read_bounded(200, vec![], body, length, CAP, || self.cancelled.get())
    }
}

#[test]
fn interrupted_confirmation_preserves_sleep_resume_until_explicit_retry() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let mount = Mount::new("transfer");
        let root = &mount.0;
        save_second_book(root);
        let id = boot(root).session().reader().book_id();
        let primary = root.join(format!("Sinopia/{id}.position"));
        let slots = || {
            ["position", "bak", "new"].map(|ext| {
                let path = primary.with_extension(ext);
                path.try_exists().unwrap().then(|| fs::read(path).unwrap())
            })
        };
        let before = slots();
        for (fault, error) in [
            (Fault::Short, Some(TransportError::Offline)),
            (Fault::Timeout, Some(TransportError::Timeout)),
            (Fault::Oversized, Some(TransportError::TooLarge)),
            (Fault::Cancel, Some(TransportError::Cancelled)),
            (Fault::None, None),
        ] {
            // Each explicit attempt reopens storage and starts a new request.
            let mut store = FileProgressStore::on_fat(root.join("Sinopia"));
            let card = Card::new(File::open(root.join("Books/B.epub")).unwrap());
            let (book, local) = snapshot(&card, &store);
            assert_eq!(book, id);
            let cancelled = Cell::new(false);
            let mut transfer = Transfer {
                fault,
                gets: 0,
                cancelled: &cancelled,
            };
            let mut client = Client::loopback(
                &mut transfer,
                8787,
                service,
                "fixture",
                "fixture",
                "sim",
                "sim",
            )
            .unwrap();
            let preview = client
                .pull_epub_at(&local, &card, limits(), || cancelled.get())
                .unwrap();
            confirm(&preview, &local, id, &store);
            let result = preview.apply_remote_at(
                &local,
                id,
                &card,
                limits(),
                || cancelled.get(),
                &mut store,
            );
            drop(card);
            assert_eq!(transfer.gets, 2);
            if let Some(error) = error {
                match result.unwrap_err() {
                    RestoreError::Review(Error::Transport(actual)) => assert_eq!(actual, error),
                    other => panic!("unexpected failure: {other:?}"),
                }
                assert_eq!(slots(), before);
                let mut app = boot(root);
                assert_eq!(app.session().displayed(), Some(SAVED));
                app.step(&mut Panel, Event::Sleep, &SHELF_LABELS).unwrap();
                assert!(app.sleeping());
                drop(app);
                check_restart(root, id);
                assert_eq!(slots(), before);
            } else {
                assert!(result.unwrap().is_some());
                assert_eq!(store.load(id).unwrap(), Some(TARGET));
                assert_eq!(boot(root).session().displayed(), Some(TARGET));
            }
        }
    }
}
