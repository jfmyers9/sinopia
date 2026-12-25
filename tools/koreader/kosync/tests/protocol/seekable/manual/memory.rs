//! Current-thread Rust heap only. A temporary allocation makes one sender's
//! live set visible above the EPUB decoder peak. It does not model TLS size.
use super::*;
use Exit::*;
use allocation_counter::measure;

const SENTINEL: usize = 128 * 1024;

#[test]
fn three_identical_read_only_checks_release_each_review() {
    let here = anchor();
    let card = Card::tide();
    for pointer in ["", "unsupported", REMOTE] {
        for cycle in 1..=3 {
            let heap = measure(|| {
                let mut fake = Fake::default();
                let mut client = fake.client(Service::BookOrbit, [record(pointer, 10)]);
                match client.manual_at_detailed(&card, here, || false) {
                    Ok(review) => {
                        assert_eq!(pointer, REMOTE);
                        assert_eq!(review.detach().comparison(), Comparison::Behind);
                    }
                    Err(ReviewError::MissingPointer) => assert!(pointer.is_empty()),
                    Err(ReviewError::RemoteUnmapped) => assert_eq!(pointer, "unsupported"),
                    Err(other) => panic!("{other:?}"),
                }
                assert_eq!(fake.methods(), ["GET"]);
            });
            println!(
                "check {cycle}: peak {} B, retained {} B",
                heap.bytes_max, heap.bytes_current
            );
            assert_eq!((heap.bytes_current, heap.count_current), (0, 0));
            assert!(heap.bytes_max <= 64 * 1024);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exit {
    Complete,
    Cancel(usize),
    Stale,
    Timeout,
}

struct Peer {
    step: Cell<usize>,
    pressure: usize,
    exit: Exit,
}

impl Sender for &Peer {
    fn send(&mut self, request: Request) -> Reply {
        let step = self.step.get() + 1;
        self.step.set(step);
        if step == self.pressure {
            std::hint::black_box(vec![0u8; SENTINEL]);
        }
        if step == 3 {
            assert_eq!(progress_put(&request), Some((Service::BookOrbit, DIGEST)));
            if self.exit == Timeout {
                return Err(TransportError::Timeout);
            }
            return receipt();
        }
        assert_eq!(
            progress_request(&request),
            Some((Service::BookOrbit, DIGEST))
        );
        match step {
            1 | 2 if self.exit == Stale => {
                // Only the final byte of the device name changes. Keep
                // comparing the complete record, even beyond a UI excerpt.
                let device = format!("{}{step}", "x".repeat(4096));
                response(
                    200,
                    json!({"document":DIGEST,"device":device,"progress":REMOTE,"percentage":0.2}),
                )
            }
            1 | 2 => record(REMOTE, 10),
            4 => published(),
            _ => panic!("unexpected retry"),
        }
    }
}

#[test]
fn detached_heap_at_each_exchange_and_cleanup() {
    let here = anchor();
    let card = Card::tide();
    for (pressure, exit) in [
        (0, Complete),
        (2, Complete),
        (3, Complete),
        (4, Complete),
        (0, Cancel(2)),
        (0, Cancel(3)),
        (0, Cancel(4)),
        (0, Timeout),
        (0, Stale),
    ] {
        let peer = Peer {
            step: Cell::new(0),
            pressure,
            exit,
        };
        let connect = || {
            Client::loopback(
                &peer,
                1,
                Service::BookOrbit,
                "fixture",
                "fixture-pass",
                "Sinopia",
                "local",
            )
            .unwrap()
        };
        let mut pending = None;
        let review = measure(|| {
            pending = Some(connect().manual_at(&card, here, || false).unwrap().detach());
        });
        let mut outcome = None;
        let confirm = measure(|| {
            outcome = Some(pending.take().unwrap().confirm(
                &mut connect(),
                Publish,
                &card,
                || Some(here),
                || exit == Cancel(peer.step.get()),
            ));
        });
        // Only the detached review crosses the two measurement scopes.
        assert_eq!(review.bytes_current + confirm.bytes_current, 0);
        assert_eq!(review.count_current + confirm.count_current, 0);
        let cancelled = Error::Transport(TransportError::Cancelled);
        let (calls, expected) = match exit {
            Complete => (4, Ok(Outcome::Published { timestamp: 123 })),
            Cancel(2) => (2, Err(Rejected(cancelled))),
            Cancel(n) => (n, Err(Unverified(cancelled))),
            Stale => (2, Err(Rejected(Error::Changed))),
            Timeout => (
                3,
                Err(Unverified(Error::Transport(TransportError::Timeout))),
            ),
        };
        assert_eq!(outcome, Some(expected));
        assert_eq!(peer.step.get(), calls);
        let peak = confirm.bytes_max + review.bytes_current as u64;
        if exit != Complete {
            assert!(peak <= 64 * 1024);
            continue;
        }
        let retained = peak - if pressure == 0 { 0 } else { SENTINEL as u64 };
        println!(
            "stage={pressure} pending={} bytes/{} allocs, peak={retained}, confirm allocs={}",
            review.bytes_current, review.count_current, confirm.count_total
        );
        assert!(review.bytes_current <= 600 && review.count_current <= 12);
        // Include the full scan when no sentinel was used. During the
        // three requests include the client, headers and live request body.
        let budget = match pressure {
            0 => 60 * 1024,
            2 => 1024,
            3 => 960,
            4 => 640,
            _ => unreachable!(),
        };
        assert!(
            retained <= budget,
            "stage {pressure}: {retained} > {budget}"
        );
    }
}
