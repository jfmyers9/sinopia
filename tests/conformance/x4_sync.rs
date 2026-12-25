//! Native side of x4_sync.test.mjs. Only the Sender is a fixture.
use sinopia_core::{BookId, ReadingPosition};
use sinopia_kosync::manual::{Anchor, Confirmation, Outcome, TransferError};
use sinopia_kosync::{Client, Error, Request, Response, Sender, Service, TransportError};
use std::io::{self, Write};

struct Pipe;

impl Sender for Pipe {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        // Check the disposable login here so the pipe never carries credentials.
        let header = |key| {
            request
                .headers
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v)
        };
        assert!(header("x-auth-user").unwrap() == "progress-only");
        assert!(header("x-auth-key").unwrap() == "d513c70327c5e88a445a05cae1aed964");
        assert_eq!(
            request.headers.len(),
            if request.method == "PUT" { 4 } else { 3 }
        );
        let line = serde_json::json!([
            request.method,
            request.url,
            header("accept"),
            header("content-type"),
            std::str::from_utf8(&request.body).unwrap()
        ]);
        println!("{line}");
        io::stdout().flush().unwrap();
        let mut body = String::new();
        io::stdin().read_line(&mut body).unwrap();
        Ok(Response {
            status: 200,
            headers: vec![],
            body: body.into_bytes(),
        })
    }
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let service = match args[1].as_str() {
        "bookorbit" => Service::BookOrbit,
        "kosync" => Service::KoSync,
        _ => unreachable!(),
    };
    let mut client = Client::loopback(
        Pipe,
        1,
        service,
        "progress-only",
        "sync-password",
        "X4 Pro",
        "x4",
    )
    .unwrap();
    // Keep the same client alive across reviews, including rejected decisions.
    let mut command = String::new();
    while io::stdin().read_line(&mut command).unwrap() != 0 {
        let (action, offset, timestamp): (&str, u64, u64) = serde_json::from_str(&command).unwrap();
        transfer(&mut client, service, action, offset, timestamp);
        println!("done");
        io::stdout().flush().unwrap();
        command.clear();
    }
}

fn transfer(
    client: &mut Client<Pipe>,
    service: Service,
    action: &str,
    offset: u64,
    timestamp: u64,
) {
    let epub = include_bytes!("../../examples/the-tide-clock.epub").as_slice();
    let local = Anchor {
        book: BookId::from_key("9ad7e5a436520384").unwrap(),
        position: ReadingPosition {
            chapter: Some(1),
            byte_offset: offset,
        },
        modified: 0,
    };
    let review = client.manual_at(&epub, local, || false).unwrap();
    if action == "first-send" {
        assert!(review.remote().is_none());
    } else {
        assert!(
            review
                .remote()
                .unwrap()
                .text
                .starts_with("sea went missing")
        );
    }
    let send = match service {
        Service::BookOrbit => Confirmation::SetBookOrbitNow(timestamp),
        Service::KoSync => Confirmation::Publish,
    };
    let stale = Err(TransferError::Rejected(Error::Changed));
    let (decision, expected) = match action {
        "first-send" | "send" => (send, Ok(Outcome::Published { timestamp })),
        "uncertain" => (send, Err(TransferError::Unverified(Error::Changed))),
        "stale-send" => (send, stale),
        "stale-restore" => (Confirmation::Restore, stale),
        "restore" => (
            Confirmation::Restore,
            Ok(Outcome::RestoreCandidate {
                target: ReadingPosition {
                    chapter: Some(0),
                    byte_offset: 54,
                },
                previous: local.position,
            }),
        ),
        _ => unreachable!(),
    };
    let pending = review.detach();
    assert_eq!(
        pending.confirm(client, decision, &epub, || Some(local), || false),
        expected
    );
}
