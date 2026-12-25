//! A scripted approval wait inside the Sender. No clocks, sockets or enrollment.
use super::{
    BOOK, Error, FileProgressStore, Mount, ProgressStore, SAVED, Sender, check_restart,
    save_second_book,
};
use sinopia_core::{Publication, ReadingPosition};
use sinopia_kosync::{
    Comparison, Document, Request, Response, Service, TransportError,
    compare_service_at_cancellable, progress_request,
};
use std::{
    cell::Cell,
    fs::{self, File},
    io::{Cursor, Seek, SeekFrom},
};

const DIGEST: &str = "cb7cb42d05988b4a87504f2163a6af36";

// Pointers straddle the exact interior word on the same reflowed page.
// The percentage and timestamp intentionally do not distinguish them.
fn reply(document: &str, scalar: usize) -> String {
    format!(
        r#"{{"document":"{document}","percentage":0.01,"timestamp":1,"progress":"/body[1]/DocFragment[3]/body[1]/p[6]/text()[1].{scalar}"}}"#
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Wait {
    Approve,
    Cancel,
    Expire,
    CancelOnReturn,
}

struct Enrollment<'a, F> {
    service: Service,
    wait: Wait,
    cancelled: &'a Cell<bool>,
    pending: usize,
    released: usize,
    during_wait: F,
    status: u16,
    body: &'a str,
}

impl<F: FnMut()> Sender for &mut Enrollment<'_, F> {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        assert_eq!(self.pending, 0, "unexpected retry");
        assert_eq!(progress_request(&request), Some((self.service, DIGEST)));
        // Deterministic ticks replace the provider's interactive approval wait.
        for tick in 1..=3 {
            self.pending += 1;
            if tick == 2 {
                (self.during_wait)();
                match self.wait {
                    Wait::Cancel => {
                        self.cancelled.set(true);
                        return Err(TransportError::Cancelled);
                    }
                    Wait::Expire => return Err(TransportError::Timeout),
                    _ => {}
                }
            }
        }
        self.released += 1;
        // X4 accepts exactly these ordered fields on the placeholder origin.
        let (prefix, media) = match self.service {
            Service::KoSync => ("", "application/vnd.koreader.v1+json"),
            Service::BookOrbit => ("/api/v1/koreader", "application/json"),
        };
        assert_eq!(request.method, "GET");
        assert_eq!(
            request.url,
            format!("http://127.0.0.1:1{prefix}/syncs/progress/{DIGEST}")
        );
        assert_eq!(
            request.headers,
            [
                ("accept".into(), media.into()),
                ("x-auth-user".into(), "fixture".into()),
                (
                    "x-auth-key".into(),
                    "ca65c9472573cc381b190e5764039326".into()
                ),
            ]
        );
        assert!(request.body.is_empty());
        let response = Response::read_bounded(
            self.status,
            vec![],
            self.body.as_bytes(),
            Some(self.body.len() as u64),
            512,
            || self.cancelled.get(),
        )?;
        if self.wait == Wait::CancelOnReturn {
            self.cancelled.set(true);
        }
        Ok(response)
    }
}

fn compare(
    file: &mut File,
    position: ReadingPosition,
    service: Service,
    wait: Wait,
    status: u16,
    body: &str,
    during_wait: impl FnMut(),
) -> Result<Comparison, Error> {
    let cancelled = Cell::new(false);
    let mut sender = Enrollment {
        service,
        wait,
        cancelled: &cancelled,
        pending: 0,
        released: 0,
        during_wait,
        status,
        body,
    };
    file.seek(SeekFrom::Start(89)).unwrap();
    let result = compare_service_at_cancellable(
        &mut sender,
        file,
        position,
        service,
        "fixture",
        "fixture-pass",
        || cancelled.get(),
    );
    assert_eq!(file.stream_position().unwrap(), 89);
    let released = matches!(wait, Wait::Approve | Wait::CancelOnReturn);
    assert_eq!(sender.pending, if released { 3 } else { 2 });
    assert_eq!(sender.released, usize::from(released));
    result
}

#[test]
fn delayed_approval_and_explicit_retry_preserve_the_reflowed_fat_passage() {
    let mount = Mount::new("delayed");
    let root = &mount.0;
    save_second_book(root);
    let id = Publication::open(BOOK).unwrap().book_id();
    let state = root.join("Sinopia");
    let progress = state.join(format!("{id}.position"));
    let saved = fs::read(&progress).unwrap();
    let position = FileProgressStore::on_fat(&state).load(id).unwrap().unwrap();
    assert_eq!(position, SAVED);
    let mut file = File::open(root.join("Books/B.epub")).unwrap();
    let exact = reply(DIGEST, 165);
    let cancelled = || Err(Error::Transport(TransportError::Cancelled));
    for (wait, status, body, expected) in [
        (Wait::Cancel, 200, exact.as_str(), cancelled()),
        (
            Wait::Expire,
            200,
            &exact,
            Err(Error::Transport(TransportError::Timeout)),
        ),
        (Wait::CancelOnReturn, 200, &exact, cancelled()),
        (Wait::Approve, 401, &exact, Err(Error::Credentials)),
        (Wait::Approve, 403, "{}", Err(Error::Credentials)),
        (Wait::Approve, 404, "{}", Err(Error::Http(404))),
        (Wait::Approve, 200, "{}", Ok(Comparison::Missing)),
        (
            Wait::Approve,
            200,
            &reply(DIGEST, 999),
            Ok(Comparison::Unmapped),
        ),
        (
            Wait::Approve,
            200,
            &reply("other", 165),
            Err(Error::WrongDocument),
        ),
        (
            Wait::Approve,
            200,
            &reply(DIGEST, 163),
            Ok(Comparison::Behind),
        ),
        (
            Wait::Approve,
            200,
            &reply(DIGEST, 166),
            Ok(Comparison::Ahead),
        ),
        (Wait::Approve, 200, &exact, Ok(Comparison::Same)),
    ] {
        for service in [Service::KoSync, Service::BookOrbit] {
            assert_eq!(
                compare(&mut file, position, service, wait, status, body, || {}),
                expected,
                "{service:?}"
            );
            assert_eq!(fs::read(&progress).unwrap(), saved);
            assert_eq!(
                FileProgressStore::on_fat(&state).load(id).unwrap(),
                Some(SAVED)
            );
        }
    }
    check_restart(root, id);
}

#[test]
fn reply_for_book_before_approval_cannot_describe_a_changed_file() {
    let mount = Mount::new("swapped-during-approval");
    let path = mount.0.join("Books/B.epub");
    let mut edited = BOOK.to_vec();
    edited[10] ^= 1; // ZIP timestamp only: same local BookId, different sampled digest.
    let original = Publication::open(BOOK).unwrap().book_id();
    assert_eq!(
        Publication::open(edited.as_slice()).unwrap().book_id(),
        original
    );

    // The sample's third chapter descriptor is outside the fingerprint
    // sectors. A damaged CRC there changes the local revision key alone.
    let mut damaged = BOOK.to_vec();
    let name = b"OPS/text/part 3.xhtml";
    let header = damaged
        .windows(name.len())
        .rposition(|bytes| bytes == name)
        .unwrap()
        - 46;
    assert_eq!(&damaged[header..header + 4], b"PK\x01\x02");
    damaged[header + 16] ^= 1;
    assert_eq!(
        Document::fingerprint(Cursor::new(&damaged))
            .unwrap()
            .digest(),
        DIGEST
    );
    assert_ne!(
        Publication::open(damaged.as_slice()).unwrap().book_id(),
        original
    );
    for changed in [edited, damaged] {
        for body in [reply(DIGEST, 165), "{}".to_owned()] {
            fs::write(&path, BOOK).unwrap();
            let mut file = File::open(&path).unwrap();
            let edit = || fs::write(&path, &changed).unwrap();
            assert_eq!(
                compare(
                    &mut file,
                    SAVED,
                    Service::BookOrbit,
                    Wait::Approve,
                    200,
                    &body,
                    edit
                ),
                Err(Error::WrongDocument)
            );
        }
    }
}
