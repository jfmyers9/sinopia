//! Desktop-only HTTP and OPDS adapters. Run blocking operations on a worker
//! when integrating them into an interactive reader.

mod import;
pub mod kosync;
pub mod opds;
mod tailscale;
mod terminal;

use std::{
    fmt,
    io::{self, Read},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub use terminal::{run_catalog, run_device_opds_with_cancel, run_opds, run_opds_with_cancel};
pub use ureq::http;
pub use url::Url;

use http::{Request, Response, StatusCode, header};
use sinopia_reader::opds::response::{Body as ResponseBody, BodyError, Step};
use ureq::{
    Agent, Body,
    config::Config,
    tls::{Certificate, RootCerts, TlsConfig},
};
use url::Host;

const MAX_HEADERS: usize = 32 * 1024;
/// Maximum serialized URL length in bytes.
pub const MAX_URL: usize = 4096;

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Check before starting local work on behalf of a cancellable transfer.
    pub fn check(&self) -> Result<(), Error> {
        if self.0.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct Limits {
    pub request_bytes: usize,
    pub response_bytes: usize,
    pub timeout: Duration,
}

impl Limits {
    pub const SYNC: Self = Self {
        request_bytes: 64 * 1024,
        response_bytes: 64 * 1024,
        timeout: Duration::from_secs(10),
    };
}

#[derive(Debug)]
pub enum Error {
    InvalidRequest,
    InvalidUrl,
    Origin,
    Redirect,
    InvalidCredentials,
    AccessDenied(StatusCode),
    Status(StatusCode),
    TooLarge,
    Timeout,
    Cancelled,
    Unavailable,
    Tls,
    Http,
    InvalidFeed,
    UnsupportedSearch,
    InvalidSearchQuery,
    InvalidEpub,
    DeviceIncompatible,
    UnsafeName,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidRequest => "invalid HTTP request",
            Self::InvalidUrl => "expected an HTTPS URL or an HTTP URL with a loopback IP",
            Self::Origin => "catalog link leaves the catalog origin",
            Self::Redirect => "invalid redirect or redirect limit reached",
            Self::InvalidCredentials => "invalid OPDS Basic credentials",
            Self::AccessDenied(status) => return write!(f, "access denied ({status})"),
            Self::Status(status) => return write!(f, "unexpected HTTP status ({status})"),
            Self::TooLarge => "network or import size limit exceeded",
            Self::Timeout => "operation timed out",
            Self::Cancelled => "operation cancelled",
            Self::Unavailable => "host or route unavailable",
            Self::Tls => "TLS verification or handshake failed",
            Self::Http => "HTTP transfer failed",
            Self::InvalidFeed => "invalid or unsupported OPDS Atom feed",
            Self::UnsupportedSearch => "this catalog page has no supported search endpoint",
            Self::InvalidSearchQuery => "enter a nonblank search query without control characters",
            Self::InvalidEpub => "invalid or unsupported EPUB",
            Self::DeviceIncompatible => "EPUB failed embedded package or reading checks",
            Self::UnsafeName => "expected a safe local EPUB basename",
            Self::Io(error) => return write!(f, "local file error ({})", error.kind()),
        };
        f.write_str(message)
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Clone)]
pub struct Client {
    agent: Agent,
    pinned_origin: Option<url::Origin>,
}

impl Default for Client {
    fn default() -> Self {
        Self::with_tls(TlsConfig::default())
    }
}

impl Client {
    /// Keep every request, including OPDS acquisition redirects, on the
    /// endpoint's scheme, host and effective port.
    pub fn same_origin(endpoint: &Url) -> Result<Self, Error> {
        check_url(endpoint)?;
        Ok(Self {
            pinned_origin: Some(endpoint.origin()),
            ..Self::default()
        })
    }

    /// Use an explicit CA for a private endpoint. This replaces the default
    /// public roots while retaining certificate and hostname verification.
    pub fn with_ca_pem(pem: &[u8]) -> Result<Self, Error> {
        let ca = Certificate::from_pem(pem).map_err(|_| Error::Tls)?;
        let config = TlsConfig::builder()
            .root_certs(RootCerts::Specific(vec![ca].into()))
            .build();
        Ok(Self::with_tls(config))
    }

    fn with_tls(tls: TlsConfig) -> Self {
        Self {
            agent: Agent::new_with_config(Self::config(tls)),
            pinned_origin: None,
        }
    }

    fn config(tls: TlsConfig) -> Config {
        Agent::config_builder()
            .tls_config(tls)
            .proxy(None)
            .http_status_as_error(false)
            .max_redirects(0)
            .max_response_header_size(MAX_HEADERS)
            .timeout_resolve(Some(Duration::from_secs(5)))
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_recv_response(Some(Duration::from_secs(10)))
            .build()
    }

    /// Single HTTP exchange for bounded protocol messages. Returns every HTTP
    /// status with its headers and body. Redirect policy belongs to the caller.
    pub fn send(
        &self,
        request: Request<Vec<u8>>,
        limits: Limits,
        cancel: &Cancellation,
    ) -> Result<Response<Vec<u8>>, Error> {
        self.send_checked(request, limits, cancel, |_, _| Ok(()))
    }

    /// Apply narrower protocol limits to the parsed response head before
    /// copying any body bytes. The transport's raw header cap still applies.
    pub fn send_checked(
        &self,
        request: Request<Vec<u8>>,
        limits: Limits,
        cancel: &Cancellation,
        check: impl FnOnce(StatusCode, &http::HeaderMap) -> Result<(), Error>,
    ) -> Result<Response<Vec<u8>>, Error> {
        let operation = Operation::new(limits.timeout, cancel)?;
        let (parts, mut body) = self
            .open(request, limits.request_bytes, &operation)?
            .into_parts();
        check(parts.status, &parts.headers)?;
        let bytes = collect_body(&mut body, limits.response_bytes, &operation)?;
        Ok(Response::from_parts(parts, bytes))
    }

    fn open(
        &self,
        mut request: Request<Vec<u8>>,
        max_body: usize,
        operation: &Operation<'_>,
    ) -> Result<Response<Body>, Error> {
        let raw_url = request.uri().to_string();
        if raw_url.len() > MAX_URL {
            return Err(Error::InvalidUrl);
        }
        let url = Url::parse(&raw_url).map_err(|_| Error::InvalidUrl)?;
        check_url(&url)?;
        if let Some(origin) = &self.pinned_origin {
            // Url canonicalizes empty userinfo away. Reject it on the input URI too.
            if request
                .uri()
                .authority()
                .is_some_and(|a| a.as_str().contains('@'))
            {
                return Err(Error::InvalidUrl);
            }
            if &url.origin() != origin {
                return Err(Error::Origin);
            }
        }
        *request.uri_mut() = url.as_str().parse().map_err(|_| Error::InvalidUrl)?;
        if request.body().len() > max_body {
            return Err(Error::TooLarge);
        }

        let mut remaining_headers = MAX_HEADERS;
        for (name, value) in request.headers_mut() {
            if matches!(
                name.as_str(),
                "host"
                    | "content-length"
                    | "transfer-encoding"
                    | "connection"
                    | "upgrade"
                    | "proxy-authorization"
                    | "proxy-connection"
                    | "te"
                    | "trailer"
            ) {
                return Err(Error::InvalidRequest);
            }
            remaining_headers = remaining_headers
                .checked_sub(name.as_str().len() + value.len() + 4)
                .ok_or(Error::TooLarge)?;
            value.set_sensitive(true);
        }
        request.headers_mut().insert(
            header::ACCEPT_ENCODING,
            header::HeaderValue::from_static("identity"),
        );
        // The transport owns redirect, proxy and TLS configuration.
        request.extensions_mut().clear();
        let request = self
            .agent
            .configure_request(request)
            .timeout_global(Some(operation.remaining()?))
            .build();
        let result = self.agent.run(request);
        operation.remaining()?;
        result.map_err(|error| http_error(error, url.scheme() == "https"))
    }
}

fn http_error(error: ureq::Error, tls: bool) -> Error {
    match error {
        ureq::Error::Timeout(_) => Error::Timeout,
        ureq::Error::LargeResponseHeader(..) | ureq::Error::BodyExceedsLimit(_) => Error::TooLarge,
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => Error::Unavailable,
        // Rustls reports certificate validation failures during I/O this way.
        ureq::Error::Io(e) if tls && e.kind() == io::ErrorKind::InvalidData => Error::Tls,
        ureq::Error::Io(e)
            if matches!(
                e.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            ) =>
        {
            Error::Timeout
        }
        ureq::Error::Io(e)
            if matches!(
                e.kind(),
                io::ErrorKind::ConnectionRefused
                    | io::ErrorKind::AddrNotAvailable
                    | io::ErrorKind::NetworkUnreachable
                    | io::ErrorKind::HostUnreachable
                    | io::ErrorKind::NotConnected
            ) =>
        {
            Error::Unavailable
        }
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => Error::Tls,
        _ => Error::Http,
    }
}

fn check_url(url: &Url) -> Result<(), Error> {
    let allowed_scheme = match (url.scheme(), url.host()) {
        ("https", Some(_)) => true,
        ("http", Some(Host::Ipv4(ip))) => ip.is_loopback(),
        ("http", Some(Host::Ipv6(ip))) => ip.is_loopback(),
        _ => false,
    };
    if !allowed_scheme
        || url.as_str().len() > MAX_URL
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::InvalidUrl);
    }
    Ok(())
}

struct Operation<'a> {
    deadline: Instant,
    cancel: &'a Cancellation,
}

impl<'a> Operation<'a> {
    fn new(timeout: Duration, cancel: &'a Cancellation) -> Result<Self, Error> {
        cancel.check()?;
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or(Error::InvalidRequest)?;
        Ok(Self { deadline, cancel })
    }

    fn remaining(&self) -> Result<Duration, Error> {
        self.cancel.check()?;
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
            .ok_or(Error::Timeout)
    }
}

impl From<BodyError> for Error {
    fn from(error: BodyError) -> Self {
        match error {
            BodyError::TooLarge => Self::TooLarge,
            BodyError::LengthMismatch | BodyError::InvalidRead => Self::Http,
            BodyError::EmptyBuffer => Self::InvalidRequest,
        }
    }
}

fn collect_body(
    body: &mut Body,
    limit: usize,
    operation: &Operation<'_>,
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    copy_body(body, limit, operation, |chunk| {
        bytes
            .try_reserve(chunk.len())
            .map_err(|_| Error::TooLarge)?;
        bytes.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok(bytes)
}

fn copy_body(
    body: &mut Body,
    limit: usize,
    operation: &Operation<'_>,
    mut write: impl FnMut(&[u8]) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut response = ResponseBody::new(limit, body.content_length())?;
    let mut reader = body.as_reader();
    let mut buffer = [0; 16 * 1024];
    loop {
        match response.step(
            &mut buffer,
            || operation.remaining().map(|_| ()),
            |buf| reader.read(buf).map_err(|e| http_error(e.into(), false)),
            &mut write,
        )? {
            Step::More(next) => response = next,
            Step::Complete => return Ok(()),
        }
    }
}
