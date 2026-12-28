use super::*;
use sinopia_core::{Publication, touch::Gesture};
use sinopia_esp32::x4::Event;
use std::{
    fs,
    sync::Mutex,
    time::{Duration, Instant},
};

const BOOK: &[u8] = include_bytes!("../../../../../../../examples/the-tide-clock.epub");
const DOC: &str = "cb7cb42d05988b4a87504f2163a6af36";
const FIRST: &str = "/body[1]/DocFragment[2]/body[1]/h1[1]/text()[1].0";
const SECOND: &str = "/body[1]/DocFragment[3]/body[1]/h1[1]/text()[1].0";
const LOCAL: ReadingPosition = ReadingPosition {
    chapter: Some(0),
    byte_offset: 0,
};

fn book() -> BookId {
    Publication::open(BOOK).unwrap().book_id()
}

fn path() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../examples/the-tide-clock.epub"
    ))
}

fn card_root() -> &'static Path {
    path().parent().unwrap()
}

const ROUTES: &[bool] = &[
    false,
    #[cfg(feature = "x4-tailnet")]
    true,
];

fn form(orbit: bool) -> Box<Form> {
    account(
        orbit,
        if orbit { "fixture" } else { "standard" },
        cfg!(feature = "x4-tailnet"),
    )
}

fn account(orbit: bool, user: &str, tailnet: bool) -> Box<Form> {
    let (mut form, origin) = if tailnet {
        (Form::tailnet(), "https://reader")
    } else {
        (Form::default(), "https://reader.example")
    };
    assert!(form.restore("demo", origin, user, orbit));
    assert_eq!(form.uses_tailnet(), tailnet);
    let tap = |x, y| Event::Touch(Gesture::Tap(x, y));
    for (y, value) in [(228, "password"), (498, "fixture-pass")] {
        form.input(tap(190, y));
        for c in value.chars() {
            let i = "1234567890qwertyuiopasdfghjkl@zxcvbnm.-_".find(c).unwrap() as u16;
            form.input(tap(32 + 46 * (i % 10), 326 + 60 * (i / 10)));
        }
        form.input(tap(396, 640));
    }
    assert!(form.fields().1 == "password" && form.fields().4 == "fixture-pass");
    Box::new(form)
}

fn wait(worker: &mut Worker) -> Outcome {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(result) = worker.poll() {
            return result;
        }
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
}

// The shared board fixture exercises the actual network fetch function,
// including the native provider in the tailnet profile.
#[test]
fn restore_reopens_and_rechecks_the_same_service_without_replaying() {
    for &tailnet in ROUTES {
        restore_on_route(tailnet);
    }
}

fn restore_on_route(tailnet: bool) {
    for orbit in [true, false] {
        let form = account(orbit, if orbit { "fixture" } else { "standard" }, tailnet);
        let mut worker = Worker::default();
        worker
            .begin_at(card_root(), Check::Progress, form, path(), book(), LOCAL)
            .unwrap();
        assert_eq!(wait(&mut worker), Outcome::Ahead);
        assert!(worker.take_form().is_none());
        assert_eq!(
            worker.upload(),
            Some(if orbit {
                Transfer::SetNow
            } else {
                Transfer::Publish
            })
        );
        assert_eq!(worker.start_scan(), Err(Outcome::Busy));
        worker
            .confirm(Transfer::Restore, path(), book(), LOCAL)
            .unwrap();
        assert_eq!(worker.upload(), None);
        assert_eq!(
            wait(&mut worker),
            Outcome::Restore(ReadingPosition {
                chapter: Some(1),
                byte_offset: 0
            })
        );
        assert_eq!(
            worker.confirm(Transfer::Restore, path(), book(), LOCAL),
            Err(Outcome::Changed)
        );
    }
}

// Fixture sits after the worker's service and write guard. It never
// decodes, logs or retains auth fields.
#[derive(Default)]
struct Script {
    methods: Vec<&'static str>,
    record: String,
    lost_readback: bool,
    web_echo: bool,
}

impl Sender for Script {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        self.methods.push(request.method);
        let body = match request.method {
            "GET" if self.lost_readback && self.methods.contains(&"PUT") => {
                return Err(TransportError::Timeout);
            }
            "GET" => self.record.clone(),
            "PUT" => {
                let (service, document) = sync::progress_put(&request).unwrap();
                assert_eq!(document, DOC);
                let mut update = String::from_utf8(request.body).unwrap();
                assert!(update.contains(FIRST));
                assert!(update.contains("\"device_id\":\"x4-"));
                let timestamp = if service == sync::Service::BookOrbit {
                    let value = update.split_once("\"timestamp\":").unwrap().1;
                    let t = value
                        .split([',', '}'])
                        .next()
                        .unwrap()
                        .parse::<u64>()
                        .unwrap();
                    assert!(t >= 1_704_067_200);
                    t
                } else {
                    assert!(!update.contains("timestamp"));
                    update.pop();
                    update.push_str(",\"timestamp\":123}");
                    123
                };
                if self.web_echo {
                    let pct = update
                        .split_once(r#""percentage":"#)
                        .unwrap()
                        .1
                        .split(',')
                        .next()
                        .unwrap();
                    update = format!(
                        r#"{{"document":"{DOC}","percentage":{pct},"progress":"{FIRST}","device":"web","device_id":"bookorbit-web","timestamp":{}}}"#,
                        timestamp + 5
                    );
                }
                self.record = update;
                format!(r#"{{"document":"{DOC}","timestamp":{timestamp}}}"#)
            }
            _ => panic!("unexpected request"),
        };
        Ok(Response {
            status: 200,
            headers: vec![],
            body: body.into_bytes(),
        })
    }
}

fn record(pointer: &str) -> String {
    format!(r#"{{"document":"{DOC}","percentage":0.4,"progress":"{pointer}"}}"#)
}

fn scripted(record: String) -> (Worker, Arc<Mutex<Script>>) {
    let script = Arc::new(Mutex::new(Script {
        record,
        ..Default::default()
    }));
    let mut worker = Worker::default();
    worker.fixture = Some(script.clone());
    (worker, script)
}

#[test]
fn setup_test_verifies_login_without_a_book_or_offer() {
    for orbit in [true, false] {
        let (mut worker, script) = scripted(r#"{"authorized":"OK"}"#.into());
        worker
            .begin(Check::Account, form(orbit), Path::new("no-book"), LOCAL)
            .unwrap();
        assert_eq!(wait(&mut worker), Outcome::AccountOk);
        assert_eq!(script.lock().unwrap().methods, ["GET"]);
        assert!(worker.upload().is_none());
        assert!(worker.take_form().is_some());
    }
}

#[test]
fn first_upload_is_explicit_service_specific_and_verified_once() {
    for (orbit, action) in [(true, Transfer::SetNow), (false, Transfer::Publish)] {
        for lost in [false, true] {
            let (mut worker, script) = scripted("{}".into());
            worker
                .begin_at(
                    card_root(),
                    Check::Progress,
                    form(orbit),
                    path(),
                    book(),
                    LOCAL,
                )
                .unwrap();
            assert_eq!(wait(&mut worker), Outcome::Missing);
            assert_eq!(worker.upload(), Some(action));
            assert_eq!(script.lock().unwrap().methods, ["GET"]);
            script.lock().unwrap().lost_readback = lost;
            worker.confirm(action, path(), book(), LOCAL).unwrap();
            assert_eq!(
                wait(&mut worker),
                if lost {
                    Outcome::Unverified
                } else {
                    Outcome::Published
                }
            );
            assert_eq!(
                worker.confirm(action, path(), book(), LOCAL),
                Err(Outcome::Changed)
            );
            assert_eq!(script.lock().unwrap().methods, ["GET", "GET", "PUT", "GET"]);
        }
    }
}

#[test]
fn refuse_invalid_direction_stale_anchor_replaced_file_and_remote_change() {
    let (mut worker, script) = scripted(record(SECOND));
    let original = book();
    let next = ReadingPosition {
        byte_offset: 18,
        ..LOCAL
    };
    for (action, current) in [(Transfer::Publish, LOCAL), (Transfer::SetNow, next)] {
        worker
            .begin_at(
                card_root(),
                Check::Progress,
                form(true),
                path(),
                original,
                LOCAL,
            )
            .unwrap();
        assert_eq!(wait(&mut worker), Outcome::Ahead);
        assert_eq!(
            worker.confirm(action, path(), original, current),
            Err(Outcome::Changed)
        );
        assert_eq!(worker.upload(), None);
    }
    assert_eq!(script.lock().unwrap().methods, ["GET"; 2]);
    let root = std::env::temp_dir().join(format!("sinopia-review-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let temp = root.join("book.epub");
    fs::write(&temp, BOOK).unwrap();
    worker
        .begin_at(
            card_root(),
            Check::Progress,
            form(true),
            &temp,
            original,
            LOCAL,
        )
        .unwrap();
    assert_eq!(wait(&mut worker), Outcome::Ahead);
    let mut replacement = BOOK.to_vec();
    replacement[10] ^= 1;
    fs::write(&temp, replacement).unwrap();
    worker
        .confirm(Transfer::SetNow, &temp, original, LOCAL)
        .unwrap();
    assert_eq!(wait(&mut worker), Outcome::Changed);
    fs::remove_file(temp).unwrap();
    fs::remove_dir(root).unwrap();
    assert_eq!(script.lock().unwrap().methods, ["GET"; 3]);

    worker
        .begin_at(
            card_root(),
            Check::Progress,
            form(true),
            path(),
            original,
            LOCAL,
        )
        .unwrap();
    assert_eq!(wait(&mut worker), Outcome::Ahead);
    script.lock().unwrap().record = record(FIRST);
    worker
        .confirm(Transfer::SetNow, path(), original, LOCAL)
        .unwrap();
    assert_eq!(wait(&mut worker), Outcome::Changed);
    assert_eq!(script.lock().unwrap().methods, ["GET"; 5]);
}

#[test]
fn no_offer_after_cancel_same_unmapped_or_legacy_review() {
    let (mut worker, script) = scripted(record(SECOND));
    worker
        .begin(Check::Progress, form(false), path(), LOCAL)
        .unwrap();
    assert_eq!(wait(&mut worker), Outcome::Ahead);
    assert_eq!(worker.upload(), None);
    worker
        .begin_at(
            card_root(),
            Check::Progress,
            form(false),
            path(),
            book(),
            LOCAL,
        )
        .unwrap();
    assert_eq!(wait(&mut worker), Outcome::Ahead);
    worker.cancel();
    assert_eq!(
        worker.confirm(Transfer::Publish, path(), book(), LOCAL),
        Err(Outcome::Changed)
    );
    for (pointer, expected) in [(FIRST, Outcome::Same), ("unknown", Outcome::Unmapped)] {
        script.lock().unwrap().record = record(pointer);
        worker
            .begin_at(
                card_root(),
                Check::Progress,
                form(false),
                path(),
                book(),
                LOCAL,
            )
            .unwrap();
        assert_eq!(wait(&mut worker), expected);
        assert_eq!(worker.upload(), None);
    }
    assert_eq!(script.lock().unwrap().methods, ["GET"; 4]);
}

#[test]
fn mapping_failures_cannot_replace_either_position() {
    let partial = ReadingPosition {
        chapter: Some(1),
        byte_offset: 17,
    };
    for orbit in [false, true] {
        for (record, position, expected) in [
            (
                format!(r#"{{"document":"{DOC}","percentage":0.4}}"#),
                LOCAL,
                Outcome::MissingPointer,
            ),
            (record(" "), LOCAL, Outcome::MissingPointer),
            (record("unsupported"), LOCAL, Outcome::Unmapped),
            (
                record("/body/DocFragment[2]/body/p/text().0"),
                LOCAL,
                Outcome::Unmapped,
            ),
            (record(SECOND), partial, Outcome::LocalUnmapped),
        ] {
            let (mut worker, script) = scripted(record.clone());
            for _ in 0..3 {
                worker
                    .begin_at(
                        card_root(),
                        Check::Progress,
                        form(orbit),
                        path(),
                        book(),
                        position,
                    )
                    .unwrap();
                assert_eq!(wait(&mut worker), expected);
                assert!(worker.passages().is_none() && worker.upload().is_none());
                for action in [Transfer::Restore, Transfer::Publish, Transfer::SetNow] {
                    assert_eq!(
                        worker.confirm(action, path(), book(), position),
                        Err(Outcome::Changed)
                    );
                }
                assert!(worker.ready().is_ok());
            }
            let peer = script.lock().unwrap();
            if expected == Outcome::LocalUnmapped {
                assert!(peer.methods.is_empty());
            } else {
                assert_eq!(peer.methods, ["GET"; 3]);
            }
            assert_eq!(peer.record, record);
        }
    }
}

#[cfg(feature = "x4-tailnet")]
#[test]
fn tailnet_deadline_does_not_claim_a_route_failure() {
    let channel = Channel {
        stop: &AtomicBool::new(false),
        fixture: None,
        stage: Cell::new(network::Stage::Network),
        approval: &Approval::default(),
        resolved: Cell::default(),
    };
    let timeout = || channel.failure(Error::Transport(TransportError::Timeout));
    assert_eq!(timeout(), Outcome::Timeout);
    for (stage, offline) in [
        (network::Stage::Peer, Outcome::Peer),
        (network::Stage::Tailnet(Outcome::Tunnel), Outcome::Tunnel),
        (
            network::Stage::Tailnet(Outcome::Transfer),
            Outcome::Transfer,
        ),
    ] {
        channel.stage.set(stage);
        assert_eq!(timeout(), Outcome::TailnetTimeout);
        assert_eq!(
            channel.failure(Error::Transport(TransportError::Offline)),
            offline
        );
    }
    for outcome in [Outcome::Certificate, Outcome::Disconnect, Outcome::Identity] {
        channel.stage.set(network::Stage::Tailnet(outcome));
        assert_eq!(timeout(), outcome);
    }
}

#[test]
fn cancellation_waits_for_release_and_never_replays_a_stale_reply() {
    let mut worker = Worker::default();
    let released = Arc::new(AtomicBool::new(false));
    let done = Arc::clone(&released);
    worker
        .spawn(move |channel| {
            while !channel.cancelled() {
                thread::yield_now()
            }
            done.store(true, Ordering::Release);
            Report::Confirmed(Outcome::Same)
        })
        .unwrap();
    assert_eq!(
        worker.spawn(|_| Report::Confirmed(Outcome::Ahead)),
        Err(Outcome::Busy)
    );
    assert_eq!(worker.poll(), None);
    worker.cancel();
    assert!(released.load(Ordering::Acquire));
    assert_eq!(worker.poll(), None);
    worker
        .spawn(|_| Report::Confirmed(Outcome::Behind))
        .unwrap();
    assert_eq!(wait(&mut worker), Outcome::Behind);
    assert_eq!(worker.poll(), None);
}

#[test]
fn service_and_direction_guard_allow_only_one_canonical_put() {
    let channel = Channel {
        stop: &AtomicBool::new(false),
        fixture: None,
        stage: Cell::new(network::Stage::Network),
        #[cfg(feature = "x4-tailnet")]
        approval: &Approval::default(),
        #[cfg(feature = "x4-tailnet")]
        resolved: Cell::default(),
    };
    let body = format!(
        r#"{{"document":"{DOC}","percentage":0.0,"progress":"{FIRST}","device":"fixture","device_id":"local"}}"#
    );
    let request = Request {
        method: "PUT",
        url: "http://127.0.0.1:1/syncs/progress".into(),
        headers: vec![
            ("accept".into(), "application/vnd.koreader.v1+json".into()),
            ("x-auth-user".into(), "standard".into()),
            ("x-auth-key".into(), "0".repeat(32)),
            ("content-type".into(), "application/json".into()),
        ],
        body: body.into_bytes(),
    };
    let standard = form(false);
    assert!(
        Http::new(&channel, &standard, false)
            .authorize(&request)
            .is_err()
    );
    assert!(
        Http::new(&channel, &form(true), true)
            .authorize(&request)
            .is_err()
    );
    let mut publish = Http::new(&channel, &standard, true);
    publish.authorize(&request).unwrap();
    assert!(publish.authorize(&request).is_err());
}

#[test]
fn behind_can_restore_but_a_missing_record_cannot() {
    let (mut worker, script) = scripted(record(FIRST));
    let local = ReadingPosition {
        chapter: Some(1),
        byte_offset: 0,
    };
    worker
        .begin_at(
            card_root(),
            Check::Progress,
            form(false),
            path(),
            book(),
            local,
        )
        .unwrap();
    assert_eq!(wait(&mut worker), Outcome::Behind);
    assert_eq!(worker.upload(), Some(Transfer::Publish));
    worker
        .confirm(Transfer::Restore, path(), book(), local)
        .unwrap();
    assert_eq!(wait(&mut worker), Outcome::Restore(LOCAL));

    script.lock().unwrap().record = "{}".into();
    worker
        .begin_at(
            card_root(),
            Check::Progress,
            form(false),
            path(),
            book(),
            local,
        )
        .unwrap();
    assert_eq!(wait(&mut worker), Outcome::Missing);
    assert_eq!(
        worker.confirm(Transfer::Restore, path(), book(), local),
        Err(Outcome::Changed)
    );
    assert_eq!(worker.upload(), None);
    assert_eq!(script.lock().unwrap().methods, ["GET"; 3]);
}

#[test]
fn detached_review_and_confirmation_release_before_reporting() {
    for &tailnet in ROUTES {
        publish_on_route(tailnet);
    }
}

fn publish_on_route(tailnet: bool) {
    for (orbit, failure) in [(false, false), (true, false), (true, true)] {
        let mut worker = Worker::default();
        let form = account(orbit, if orbit { "publish" } else { "send" }, tailnet);
        worker
            .spawn(move |channel| {
                let result = channel.review(
                    form,
                    card_root(),
                    path().to_owned(),
                    book(),
                    LOCAL,
                    [2, 4, 6, 8, 10, 12],
                );
                network::assert_released(1, tailnet);
                result
            })
            .unwrap();
        assert_eq!(wait(&mut worker), Outcome::Ahead);
        let offer = worker.pending.take().unwrap();
        let action = offer
            .validate(offer.upload(), path(), book(), LOCAL)
            .unwrap();
        worker
            .spawn(move |channel| {
                if failure {
                    network::fail_release();
                }
                let result = offer.confirm(channel, action);
                network::assert_released(3, tailnet);
                Report::Confirmed(result)
            })
            .unwrap();
        assert_eq!(
            wait(&mut worker),
            if failure {
                Outcome::Unverified
            } else {
                Outcome::Published
            }
        );
    }
}

/// Exercise an error after the last byte on the same stack as a normal
/// catalog job. Faults and station traces are local to the worker thread.
pub(super) fn failed_catalog_release_then_retry(root: &Path, private: bool) {
    let fetch = |form: Box<Form>, fail| {
        let root = root.to_owned();
        let job = Job::start(move |stop| {
            if fail {
                network::fail_release();
            }
            let result = catalog::get(
                form,
                "/api/v1/opds/8/download".into(),
                true,
                &root,
                &|| stop.load(Ordering::Acquire),
                &|_| {},
            );
            network::assert_released(1, private);
            result
        })
        .unwrap();
        job.handle.join().unwrap()
    };
    let Reply::Failure(form, _) = fetch(account(true, "fixture", private), true) else {
        panic!("station shutdown failure must invalidate the response");
    };
    assert_eq!(fs::read_dir(root.join("Sinopia/Books")).unwrap().count(), 1);
    assert!(matches!(fetch(form, false), Reply::Duplicate));
}

#[test]
fn first_bookorbit_web_echo_reports_in_sync_without_claiming_a_device_receipt() {
    let (mut worker, script) = scripted("{}".into());
    script.lock().unwrap().web_echo = true;
    worker
        .begin_at(
            card_root(),
            Check::Progress,
            form(true),
            path(),
            book(),
            LOCAL,
        )
        .unwrap();
    assert_eq!(wait(&mut worker), Outcome::Missing);
    worker
        .confirm(Transfer::SetNow, path(), book(), LOCAL)
        .unwrap();
    assert_eq!(wait(&mut worker), Outcome::Same);
    assert_eq!(script.lock().unwrap().methods, ["GET", "GET", "PUT", "GET"]);
    assert!(worker.upload().is_none());
}
