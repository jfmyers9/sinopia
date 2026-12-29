//! One explicit operation, one immutable account and one HTTPS origin.
//! Only the installed userspace proxy resolves or contacts the remote host.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use sinopia_kosync::{
    self as sync, Client, FileSource, Request, Response, Sender, Service, TransportError,
    manual::{Confirmation, Outcome, ReviewError, TransferError},
};
use sinopia_reader::opds::catalog;
use std::{
    cell::RefCell,
    fs::{self, File},
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    time::{Duration, SystemTime},
};

const PROXY: &str = "127.0.0.1:1056";
const OFFLINE: &str = "Check Wi-Fi, Tailscale and the HTTPS name.";
const LIMIT: u64 = catalog::DEVICE_EPUB_BYTES as u64;
const UNVERIFIED: &str = "Update unverified. Check progress before trying again.";

pub(super) enum Task {
    Test,
    Feed(String),
    Download(String, PathBuf),
    Review,
    Confirm(Box<Pending>, bool),
}

pub(super) enum Reply {
    Status(&'static str),
    Review(Box<Pending>),
    Restore(ReadingPosition),
    Feed(Vec<Entry>),
    Downloaded(PathBuf),
}
type Result<T> = core::result::Result<T, &'static str>;

fn agent(proxy: &str, tls: ureq::tls::TlsConfig) -> Result<ureq::Agent> {
    let proxy = ureq::Proxy::new(&format!("http://{proxy}")).map_err(|_| OFFLINE)?;
    Ok(ureq::Agent::config_builder()
        .proxy(Some(proxy))
        .tls_config(tls)
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .max_response_header_size(8192)
        .timeout_global(Some(Duration::from_secs(25)))
        .build()
        .new_agent())
}

pub(super) fn origin(value: &str) -> Option<String> {
    let value = value
        .strip_prefix("https://")
        .unwrap_or(value)
        .to_ascii_lowercase();
    let name = if let Some((name, port)) = value.split_once(':') {
        if !port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u16>().ok()? == 0 {
            return None;
        }
        name
    } else {
        &value
    };
    sinopia_reader::sync::tailnet_host(name).then(|| format!("https://{value}"))
}

fn proxy_ready() -> bool {
    let addr: SocketAddr = PROXY.parse().unwrap();
    TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
}

#[cfg(all(target_arch = "arm", target_os = "linux"))]
fn start_installed(cancel: &AtomicBool) -> bool {
    use std::process::{Command, Stdio};
    // Never replace a daemon, provision a node, run 'up' or change a user's
    // persisted running preference. KOReader owns the existing identity.
    if !Path::new("/var/local/koreader-tailscale/tailscaled.state").is_file()
        || !Command::new("pidof")
            .arg("tailscaled")
            .stdout(Stdio::null())
            .status()
            .is_ok_and(|s| s.code() == Some(1))
        || cancel.load(Ordering::Acquire)
    {
        return false;
    }
    // Start the daemon inside its reaper. Failure to allocate a thread
    // must not leave an unowned child behind.
    let Ok(reaper) = std::thread::Builder::new().spawn(|| {
        if let Ok(mut child) =
            Command::new("/mnt/us/koreader/plugins/tailscale.koplugin/bin/tailscaled")
                .args([
                    "--statedir=/var/local/koreader-tailscale/",
                    "--tun=userspace-networking",
                    "--socks5-server=127.0.0.1:1055",
                    "--outbound-http-proxy-listen=127.0.0.1:1056",
                ])
                .env("SSL_CERT_FILE", "/mnt/us/koreader/data/ca-bundle.crt")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        {
            let _ = child.wait();
        }
    }) else {
        return false;
    };
    for _ in 0..40 {
        if cancel.load(Ordering::Acquire) || reaper.is_finished() {
            break;
        }
        if proxy_ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    false
}

struct Http<'a> {
    agent: ureq::Agent,
    origin: String,
    cancel: &'a AtomicBool,
    publish: bool,
}

impl Sender for Http<'_> {
    fn send(&mut self, req: Request) -> core::result::Result<Response, TransportError> {
        use TransportError::{Cancelled, Offline};
        if self.cancel.load(Ordering::Acquire) {
            return Err(Cancelled);
        }
        let service = sync::auth_request(&req)
            .or_else(|| sync::progress_request(&req).map(|r| r.0))
            .or_else(|| {
                if self.publish {
                    sync::progress_put(&req).map(|r| r.0)
                } else {
                    None
                }
            });
        if service != Some(Service::BookOrbit) {
            return Err(Offline);
        }
        let url = format!(
            "{}{}",
            self.origin,
            req.url.strip_prefix("http://127.0.0.1:1").ok_or(Offline)?
        );
        let mut res = if req.method == "GET" {
            let mut get = self.agent.get(&url);
            for (k, v) in req.headers {
                get = get.header(k, v);
            }
            get.call()
        } else {
            let mut put = self.agent.put(&url);
            for (k, v) in req.headers {
                put = put.header(k, v);
            }
            if self.cancel.load(Ordering::Acquire) {
                return Err(Cancelled);
            }
            put.send(req.body.as_slice())
        }
        .map_err(|_| Offline)?;
        let mut headers = Vec::new();
        for (k, v) in res.headers() {
            if headers.len() >= sync::MAX_HEADERS {
                return Err(TransportError::TooLarge);
            }
            headers.push((k.to_string(), v.to_str().map_err(|_| Offline)?.to_owned()));
        }
        let length = res
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()?.parse().ok());
        Response::read_bounded(
            res.status().as_u16(),
            headers,
            res.body_mut().as_reader(),
            length,
            sync::BODY_LIMIT,
            || self.cancel.load(Ordering::Acquire),
        )
    }
}

pub(super) fn run(
    task: Task,
    fields: [String; 5],
    book: Option<(PathBuf, Anchor)>,
    cancel: &AtomicBool,
) -> Result<Reply> {
    exchange(task, fields, book, cancel, || {
        let cancelled = || cancel.load(Ordering::Acquire);
        if !proxy_ready() {
            #[cfg(all(target_arch = "arm", target_os = "linux"))]
            if !start_installed(cancel) {
                return Err("Start Tailscale in KOReader first.");
            }
            #[cfg(not(all(target_arch = "arm", target_os = "linux")))]
            return Err("Start Tailscale in KOReader first.");
        }
        if cancelled() {
            return Err(OFFLINE);
        }
        agent(PROXY, ureq::tls::TlsConfig::default())
    })
}

fn exchange(
    task: Task,
    fields: [String; 5],
    book: Option<(PathBuf, Anchor)>,
    cancel: &AtomicBool,
    connect: impl FnOnce() -> Result<ureq::Agent>,
) -> Result<Reply> {
    let [server, user, key, opds, pass] = fields;
    let origin = origin(&server).ok_or("Use a full machine.tailnet.ts.net name.")?;
    let catalog = matches!(task, Task::Feed(_) | Task::Download(..));
    if catalog && !sinopia_reader::opds::valid_basic_credentials(&opds, &pass) {
        return Err("Enter your OPDS username and password.");
    }
    if !catalog && (user.is_empty() || key.is_empty()) {
        return Err("Enter your sync username and password.");
    }
    let cancelled = || cancel.load(Ordering::Acquire);
    if cancelled() {
        return Err(OFFLINE);
    }
    let agent = connect()?;

    if let Task::Feed(path) | Task::Download(path, _) = &task {
        // Paths come exclusively from the pinned OPDS parser or its root.
        if !catalog::valid_path(path) {
            return Err("Invalid catalog link.");
        }
        let auth = STANDARD.encode(format!("{opds}:{pass}"));
        let mut res = agent
            .get(format!("{origin}{path}"))
            .header("authorization", format!("Basic {auth}"))
            .call()
            .map_err(|_| OFFLINE)?;
        if res.status() != 200 {
            return Err("Check the OPDS login and catalog URL.");
        }
        let length = res
            .headers()
            .get("content-length")
            .map(|v| v.to_str().ok()?.parse::<u64>().ok());
        if length == Some(None) {
            return Err("Invalid response size.");
        }
        let length = length.flatten();
        let mut reader = res.body_mut().as_reader();
        if let Task::Download(_, dir) = task {
            return download(&dir, &mut reader, length, &cancelled)
                .map(Reply::Downloaded)
                .map_err(|e| match e.kind() {
                    io::ErrorKind::AlreadyExists => "Book or staging file already exists.",
                    io::ErrorKind::FileTooLarge => "Book exceeds the reader limits.",
                    _ => "Could not save a readable EPUB.",
                });
        }
        let mut data = Vec::new();
        data.try_reserve_exact(catalog::MAX_FEED_BYTES)
            .map_err(|_| "Not enough memory.")?;
        copy(
            &mut reader,
            &mut data,
            length,
            catalog::MAX_FEED_BYTES as u64,
            &cancelled,
        )
        .map_err(|_| "Catalog too large or incomplete.")?;
        return catalog::parse(&data, path)
            .map(Reply::Feed)
            .map_err(|_| "Cannot read this OPDS feed.");
    }
    let http = Http {
        agent,
        origin,
        cancel,
        publish: matches!(task, Task::Confirm(_, true)),
    };
    let mut client = Client::loopback(
        http,
        1,
        Service::BookOrbit,
        &user,
        &key,
        "Sinopia PW5",
        "sinopia-pw5",
    )
    .map_err(|_| "Check your sync credentials.")?;
    if matches!(task, Task::Test) {
        client.authorize().map_err(failure)?;
        return Ok(Reply::Status("Signed in through Tailscale."));
    }
    let (path, anchor) = book.ok_or("Open a book first.")?;
    let source = FileSource(RefCell::new(
        File::open(path).map_err(|_| "Cannot reopen the book.")?,
    ));
    if let Task::Confirm(pending, publish) = task {
        let confirm = if publish {
            Confirmation::bookorbit_now(SystemTime::now()).ok_or("Check the Kindle clock.")?
        } else {
            Confirmation::Restore
        };
        return match pending.confirm(&mut client, confirm, &source, || Some(anchor), cancelled) {
            Ok(Outcome::RestoreCandidate { target, .. }) => Ok(Reply::Restore(target)),
            Ok(Outcome::Published { .. }) => Ok(Reply::Status("BookOrbit position verified.")),
            Ok(Outcome::Unchanged) => Ok(Reply::Status("Already at this passage.")),
            Err(TransferError::Unverified(_)) => Err(UNVERIFIED),
            Err(TransferError::Rejected(e)) => Err(failure(e)),
        };
    }
    let review = client
        .manual_at_detailed(&source, anchor, cancelled)
        .map_err(|e| match e {
            ReviewError::Other(e) => failure(e),
            _ => "Cannot match both passages in this EPUB.",
        })?
        .detach();
    match review.comparison() {
        Comparison::Same => Ok(Reply::Status("Already at the same passage.")),
        Comparison::Unmapped => Err("Cannot match the server passage."),
        _ => Ok(Reply::Review(Box::new(review))),
    }
}

fn failure(e: sync::Error) -> &'static str {
    match e {
        sync::Error::Credentials | sync::Error::Http(401 | 403) => {
            "Check your sync username and password."
        }
        sync::Error::Changed => "Book or server changed. Check progress again.",
        sync::Error::Transport(_) => OFFLINE,
        _ => "Could not verify BookOrbit progress.",
    }
}

fn copy(
    reader: &mut impl Read,
    out: &mut impl Write,
    expected: Option<u64>,
    limit: u64,
    cancel: &dyn Fn() -> bool,
) -> io::Result<()> {
    use sinopia_reader::opds::response::{Body, BodyError, Step};
    struct Failed(io::Error);
    impl From<BodyError> for Failed {
        fn from(e: BodyError) -> Self {
            Self(
                if matches!(e, BodyError::TooLarge) {
                    io::ErrorKind::FileTooLarge
                } else {
                    io::ErrorKind::InvalidData
                }
                .into(),
            )
        }
    }
    let mut buf = [0; 8192];
    let mut body = Body::new(limit as usize, expected).map_err(|_| io::ErrorKind::FileTooLarge)?;
    loop {
        let step = body
            .step(
                &mut buf,
                || {
                    if cancel() {
                        Err(Failed(io::ErrorKind::Interrupted.into()))
                    } else {
                        Ok(())
                    }
                },
                |b| reader.read(b).map_err(Failed),
                |b| out.write_all(b).map_err(Failed),
            )
            .map_err(|e| e.0)?;
        match step {
            Step::More(next) => body = next,
            Step::Complete => return Ok(()),
        }
    }
}

fn download(
    dir: &Path,
    reader: &mut impl Read,
    length: Option<u64>,
    cancel: &dyn Fn() -> bool,
) -> io::Result<PathBuf> {
    let check = || {
        if cancel() {
            Err(io::ErrorKind::Interrupted.into())
        } else {
            Ok(())
        }
    };
    check()?;
    let tmp = dir.join(".sinopia-import.tmp");
    let mut f = File::options()
        .create_new(true)
        .read(true)
        .write(true)
        .open(&tmp)?;
    let result = (|| {
        copy(reader, &mut f, length, LIMIT, cancel)?;
        f.sync_all()?;
        let id = sinopia_device::validate::book(&f, &check)?;
        drop(f);
        let dest = dir.join(format!("{id}.epub"));
        // The foreground launcher owns this directory on the unmounted USB volume.
        match dest.symlink_metadata() {
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        check()?;
        fs::rename(&tmp, &dest)?;
        Ok(dest)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
    };
    use ureq::tls::{Certificate, RootCerts, TlsConfig};

    #[test]
    fn strict_origin_and_cancellation() {
        assert_eq!(
            origin("Books.Example.ts.net:8443").unwrap(),
            "https://books.example.ts.net:8443"
        );
        for bad in [
            "http://m.t.ts.net",
            "m.ts.net",
            "a.b.c.ts.net",
            "m.t.ts.net@attacker.com",
            "m.t.ts.net:0",
            "m.t.ts.net/path",
            "127.0.0.1",
            "m.t.ts.net#",
            "a.b.ts.net:65536",
            "foo@a.b.ts.net",
            "xn--a.t.ts.net",
        ] {
            assert!(origin(bad).is_none());
        }
        let mut bytes = Vec::new();
        assert!(copy(&mut &b"abc"[..], &mut bytes, None, 2, &|| false).is_err());
        assert!(bytes.is_empty());
        assert!(copy(&mut &b"abc"[..], &mut bytes, Some(4), 4, &|| false).is_err());
        assert!(copy(&mut &b"abc"[..], &mut bytes, None, 8, &|| true).is_err());
    }

    #[test]
    fn through_connect_login_browse_download_restore_and_verified_publish() {
        let mut peer = Command::new("python3")
            .args(["-B", "device/test_proxy.py"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(peer.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let (port, tmp) = line
            .trim_end()
            .split_once(' ')
            .expect("local TLS peer started");
        let dir = PathBuf::from(tmp);
        let cert = Certificate::from_pem(&fs::read(dir.join("cert")).unwrap()).unwrap();
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::new_with_certs(&[cert]))
            .build();
        let fields = [
            "books.fixture.ts.net",
            "progress-only",
            "sync-password",
            "books-only",
            "catalog-password",
        ]
        .map(String::from);
        let private = dir.join("private");
        profile::save(&private, &fields).unwrap();
        assert_eq!(profile::load(&private).unwrap(), fields);
        fs::write(private.join("bookorbit.new"), "interrupted").unwrap();
        profile::save(&private, &fields).unwrap();
        assert_eq!(profile::load(&private).unwrap(), fields);
        assert!(!private.join("bookorbit.new").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                private
                    .join("bookorbit")
                    .metadata()
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        profile::forget(&private).unwrap();
        assert!(profile::load(&private).is_none());
        let cancel = AtomicBool::new(false);
        let mut call = |task, book, count| {
            peer.stdin
                .as_mut()
                .unwrap()
                .write_all(&[1; 4][..count])
                .unwrap();
            exchange(task, fields.clone(), book, &cancel, || {
                agent(&format!("127.0.0.1:{port}"), tls.clone())
            })
        };
        assert!(matches!(
            call(Task::Test, None, 1).unwrap(),
            Reply::Status(_)
        ));
        assert!(call(Task::Feed(format!("{ROOT}/redirect")), None, 1).is_err());
        let Reply::Feed(rows) = call(Task::Feed(ROOT.into()), None, 1).unwrap() else {
            core::panic!()
        };
        assert_eq!(rows.len(), 1);
        let download = || Task::Download(rows[0].path.clone(), dir.clone());
        let Reply::Downloaded(path) = call(download(), None, 1).unwrap() else {
            core::panic!()
        };
        let epub = include_bytes!("../../../../examples/the-tide-clock.epub").as_slice();
        assert_eq!(fs::read(&path).unwrap(), epub);
        assert!(call(download(), None, 1).is_err());
        assert!(!dir.join(".sinopia-import.tmp").exists());
        let book = sinopia_core::Publication::open(epub).unwrap().book_id();
        let anchor = Anchor {
            book,
            position: ReadingPosition {
                chapter: Some(1),
                byte_offset: 439,
            },
            modified: 0,
        };
        let here = || Some((path.clone(), anchor));
        let Reply::Review(p) = call(Task::Review, here(), 1).unwrap() else {
            core::panic!()
        };
        assert_eq!(p.comparison(), Comparison::Behind);
        let mut orbit = Orbit::new(
            PathBuf::new(),
            None,
            Arc::new(|| core::panic!("no transfer")),
        );
        orbit.page = Page::Review(p);
        let mut frame = Frame::new(1236, 1648, 1236 * 1648).unwrap();
        orbit.draw(&mut frame, sinopia_fonts::SERIF).unwrap();
        let tap = Event::Touch(Gesture::Tap(620, 1280));
        assert_eq!(orbit.input(tap, &frame, Some(anchor)), Change::Redraw);
        assert!(matches!(orbit.page, Page::Confirm(_, true)));
        orbit.draw(&mut frame, sinopia_fonts::SERIF).unwrap();
        assert_eq!(orbit.input(tap, &frame, Some(anchor)), Change::None);
        assert!(orbit.job.is_none());
        orbit.input(
            Event::Command(sinopia_core::controls::Command::Back),
            &frame,
            Some(anchor),
        );
        let Page::Review(p) = orbit.page else {
            core::panic!()
        };
        assert_eq!(p.reader_position(), anchor.position);
        let Reply::Restore(pos) = call(Task::Confirm(p, false), here(), 1).unwrap() else {
            core::panic!()
        };
        assert_eq!(
            pos,
            ReadingPosition {
                chapter: Some(0),
                byte_offset: 54
            }
        );
        let Reply::Review(p) = call(Task::Review, here(), 1).unwrap() else {
            core::panic!()
        };
        assert!(matches!(
            call(Task::Confirm(p, true), here(), 3).unwrap(),
            Reply::Status("BookOrbit position verified.")
        ));
        assert!(matches!(
            call(Task::Review, here(), 1).unwrap(),
            Reply::Status("Already at the same passage.")
        ));
        drop(peer.stdin.take());
        assert!(peer.wait().unwrap().success());
    }
}
