//! Host adapter boundary. Only a literal loopback origin can be constructed.
mod stats;
use crate::{Document, Error, Local};
use serde::{Deserialize, Serialize};
pub use stats::*;
use std::io::{ErrorKind, Read};

pub const BODY_LIMIT: usize = 16 * 1024;
pub const HEADER_LIMIT: usize = 8 * 1024;
pub const MAX_HEADERS: usize = 64;
pub type Headers = Vec<(String, String)>;

// Deliberately no Debug on requests or clients. X-Auth-Key is a reusable secret.
pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Headers,
    pub body: Vec<u8>,
}

pub struct Response {
    pub status: u16,
    pub headers: Headers,
    pub body: Vec<u8>,
}

fn headers_fit(headers: &Headers) -> bool {
    headers.len() <= MAX_HEADERS
        && headers
            .iter()
            .try_fold(HEADER_LIMIT, |left, (name, value)| {
                left.checked_sub(name.len())?.checked_sub(value.len())
            })
            .is_some()
}

impl Response {
    /// Collect one framed response body for a synchronous, on-demand sender.
    /// The host must bound headers during parsing, enforce deadlines, and
    /// supply a decoded reader ending at this message boundary (never a raw
    /// connection). Pass the expected decoded length when known. Any error
    /// discards partial data, including a syntactically valid JSON prefix.
    pub fn read_bounded(
        status: u16,
        headers: Headers,
        mut source: impl Read,
        length: Option<u64>,
        limit: usize,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, TransportError> {
        if cancelled() {
            return Err(TransportError::Cancelled);
        }
        let limit = limit.min(BODY_LIMIT);
        if !headers_fit(&headers) || length.is_some_and(|n| n > limit as u64) {
            return Err(TransportError::TooLarge);
        }
        let capacity = length.unwrap_or(limit as u64) as usize;
        let mut body = Vec::new();
        body.try_reserve_exact(capacity)
            .map_err(|_| TransportError::TooLarge)?;
        let mut block = [0u8; 512];
        loop {
            // One extra byte distinguishes EOF at the cap from truncation.
            let take = block.len().min(capacity - body.len() + 1);
            let read = source.read(&mut block[..take]);
            if cancelled() {
                return Err(TransportError::Cancelled);
            }
            let n = read.map_err(|error| match error.kind() {
                ErrorKind::TimedOut | ErrorKind::WouldBlock => TransportError::Timeout,
                _ => TransportError::Offline,
            })?;
            if n == 0 {
                if length.is_some() && body.len() != capacity {
                    return Err(TransportError::Offline);
                }
                return Ok(Self {
                    status,
                    headers,
                    body,
                });
            }
            if n > take || n > capacity - body.len() {
                return Err(TransportError::TooLarge);
            }
            body.extend_from_slice(&block[..n]);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum TransportError {
    Offline,
    Timeout,
    Cancelled,
    TooLarge,
}

/// No redirects, retries or credential logging. Enforce limits while reading.
pub trait Sender {
    fn send(&mut self, request: Request) -> Result<Response, TransportError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    KoSync,
    BookOrbit,
}

impl Service {
    fn profile(self) -> (&'static str, &'static str) {
        match self {
            Self::KoSync => ("", "application/vnd.koreader.v1+json"),
            Self::BookOrbit => ("/api/v1/koreader", "application/json"),
        }
    }
}

const PROGRESS_PATH: &str = "/syncs/progress";

fn digest(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn service_route<'a>(url: &'a str, headers: &[(String, String)]) -> Option<(Service, &'a str)> {
    let [(accept, media), (username, user), (auth, key)] = headers else {
        return None;
    };
    if accept != "accept"
        || username != "x-auth-user"
        || auth != "x-auth-key"
        || !valid_field(user)
        || !digest(key)
    {
        return None;
    }
    let path = url.strip_prefix("http://127.0.0.1:1")?;
    [Service::KoSync, Service::BookOrbit]
        .into_iter()
        .find_map(|service| {
            let (prefix, expected) = service.profile();
            let suffix = path.strip_prefix(prefix)?;
            (media == expected).then_some((service, suffix))
        })
}

fn progress_route<'a>(url: &'a str, headers: &[(String, String)]) -> Option<(Service, &'a str)> {
    let (service, route) = service_route(url, headers)?;
    Some((service, route.strip_prefix(PROGRESS_PATH)?))
}

/// Recognize only the canonical read-only login check emitted by Client.
pub fn auth_request(request: &Request) -> Option<Service> {
    let (service, path) = service_route(&request.url, &request.headers)?;
    (request.method == "GET" && request.body.is_empty() && path == "/users/auth").then_some(service)
}

/// Recognize only the exact port-1 progress GET emitted for a comparison.
/// Returns the service and borrowed document digest without URL normalization.
/// Check the service against the configured provider before forwarding. The
/// auth headers are checked for shape only. Keep both values private.
pub fn progress_request(request: &Request) -> Option<(Service, &str)> {
    if request.method != "GET" || !request.body.is_empty() {
        return None;
    }
    let (service, suffix) = progress_route(&request.url, &request.headers)?;
    let document = suffix.strip_prefix('/')?;
    digest(document).then_some((service, document))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Update<'a> {
    #[serde(borrow)]
    device: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    device_id: std::borrow::Cow<'a, str>,
    document: &'a str,
    percentage: f64,
    progress: &'a str,
    // Absence is distinct from null, zero or an invalid event time.
    #[serde(
        default,
        deserialize_with = "event_time",
        skip_serializing_if = "Option::is_none"
    )]
    timestamp: Option<u64>,
}

fn event_time<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<u64>, D::Error> {
    std::num::NonZeroU64::deserialize(input).map(|time| Some(time.get()))
}

// Only the fully indexed text form generated by the EPUB encoder. This
// checks syntax. The manual review independently proves the exact passage.
fn indexed_text(pointer: &str) -> Option<()> {
    fn number(value: &str) -> Option<u32> {
        if value.starts_with('0') && value.len() > 1 || !value.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        value.parse().ok()
    }
    let rest = pointer.strip_prefix("/body[1]/DocFragment[")?;
    let (fragment, rest) = rest.split_once("]/body[1]/")?;
    number(fragment).filter(|n| *n > 0)?;
    let (path, offset) = rest.rsplit_once('.')?;
    number(offset)?;
    for (depth, step) in path.rsplit('/').enumerate() {
        let (name, index) = step.strip_suffix(']')?.split_once('[')?;
        number(index).filter(|n| *n > 0)?;
        let valid = if depth == 0 {
            name == "text()"
        } else {
            !name.is_empty()
                && name.len() <= 64
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
        };
        if depth >= 64 || !valid {
            return None;
        }
    }
    Some(())
}

/// Recognize a port-1 manual progress PUT and borrow its document digest.
/// Require the selected provider and a separately confirmed transfer before
/// forwarding. This validates wire fields only and grants no write authority.
pub fn progress_put(request: &Request) -> Option<(Service, &str)> {
    let ((name, value), headers) = request.headers.split_last()?;
    if request.method != "PUT"
        || name != "content-type"
        || value != "application/json"
        || request.body.len() > 4096
        || request.body.first() != Some(&b'{')
    {
        return None;
    }
    let (service, "") = progress_route(&request.url, headers)? else {
        return None;
    };
    let update: Update<'_> = serde_json::from_slice(&request.body).ok()?;
    if !digest(update.document)
        || !valid_field(&update.device)
        || !valid_field(&update.device_id)
        || !(0.0..=1.0).contains(&update.percentage)
        || update.timestamp.is_some() != (service == Service::BookOrbit)
        || update.progress.len() > 1024
    {
        return None;
    }
    indexed_text(update.progress)?;
    Some((service, update.document))
}

pub struct Client<S> {
    sender: S,
    pub(super) identity: Identity,
    key: String,
}

// Detached reviews keep the account and publishing identity, never a
// sender or the reusable authentication key. The host pins the HTTPS origin.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Identity {
    pub(super) service: Service,
    port: u16,
    username: String,
    device: String,
    pub(super) device_id: String,
}

#[derive(Debug, Deserialize, PartialEq)]
pub struct Remote {
    pub document: String,
    pub percentage: f64,
    pub progress: Option<String>,
    pub device: Option<String>,
    pub device_id: Option<String>,
    pub timestamp: Option<u64>,
}

#[derive(Deserialize)]
struct Receipt {
    document: String,
    timestamp: u64,
}

fn valid_field(s: &str) -> bool {
    s.len() <= 256 && !s.trim().is_empty() && !s.chars().any(char::is_control)
}

impl<S: Sender> Client<S> {
    pub fn loopback(
        sender: S,
        port: u16,
        service: Service,
        username: &str,
        password: &str,
        device: &str,
        device_id: &str,
    ) -> Result<Self, Error> {
        if !valid_field(username) || password.is_empty() {
            return Err(Error::Credentials);
        }
        if !valid_field(device) || !valid_field(device_id) || port == 0 {
            return Err(Error::InvalidLocal);
        }
        Ok(Self {
            sender,
            identity: Identity {
                service,
                port,
                username: username.into(),
                device: device.into(),
                device_id: device_id.into(),
            },
            key: format!("{:x}", md5::compute(password)),
        })
    }

    fn request(&mut self, path: &str, payload: Option<Vec<u8>>) -> Result<Vec<u8>, Error> {
        // Build one set of wire headers only for the lifetime of this request.
        let (prefix, accept) = self.identity.service.profile();
        let port = self.identity.port;
        let mut headers = Vec::with_capacity(if payload.is_some() { 4 } else { 3 });
        headers.push(("accept".into(), accept.into()));
        headers.push(("x-auth-user".into(), self.identity.username.clone()));
        headers.push(("x-auth-key".into(), self.key.clone()));
        let method = if payload.is_some() {
            headers.push(("content-type".into(), "application/json".into()));
            if path == stats::PATH { "POST" } else { "PUT" }
        } else {
            "GET"
        };
        let body = payload.unwrap_or_default();
        if body.len() > BODY_LIMIT {
            return Err(Error::TooLarge);
        }
        let response = self
            .sender
            .send(Request {
                method,
                url: format!("http://127.0.0.1:{port}{prefix}{path}"),
                headers,
                body,
            })
            .map_err(Error::Transport)?;
        match response.status {
            200 => (),
            201 if method == "POST" => (),
            401 | 403 => return Err(Error::Credentials),
            409 | 412 => return Err(Error::Changed),
            202 => return Err(Error::Pending),
            code => return Err(Error::Http(code)),
        }
        if response.body.len() > BODY_LIMIT || !headers_fit(&response.headers) {
            return Err(Error::TooLarge);
        }
        // Serde can deserialize positional arrays into named structs. These
        // endpoints require JSON objects, including the empty record.
        if response.body.trim_ascii_start().first() != Some(&b'{') {
            return Err(Error::InvalidResponse);
        }
        Ok(response.body)
    }

    pub fn authorize(&mut self) -> Result<(), Error> {
        #[derive(Deserialize)]
        struct Auth {
            authorized: String,
        }
        let body = self.request("/users/auth", None)?;
        let result: Auth = serde_json::from_slice(&body).map_err(|_| Error::InvalidResponse)?;
        if result.authorized != "OK" {
            return Err(Error::Credentials);
        }
        Ok(())
    }

    pub(crate) fn get(&mut self, document: &Document) -> Result<Option<Remote>, Error> {
        let body = self.request(&format!("{PROGRESS_PATH}/{}", document.0), None)?;
        // Only an empty object denotes an empty record. A 404 or malformed
        // success must never unlock a first write.
        // Recognize exactly {} with JSON whitespace. Building a Value tree
        // first can amplify a small array of ignored fields into hundreds of KiB.
        if body
            .iter()
            .copied()
            .filter(|b| !matches!(b, b' ' | b'\n' | b'\r' | b'\t'))
            .eq(*b"{}")
        {
            return Ok(None);
        }
        // Validate UTF-8 even for extension fields skipped by the typed decoder.
        let text = std::str::from_utf8(&body).map_err(|_| Error::InvalidResponse)?;
        let remote: Remote = serde_json::from_str(text).map_err(|_| Error::InvalidResponse)?;
        if remote.document != document.0 {
            return Err(Error::WrongDocument);
        }
        if !(0.0..=1.0).contains(&remote.percentage) {
            return Err(Error::InvalidResponse);
        }
        Ok(Some(remote))
    }

    pub(crate) fn put(&mut self, local: &Local, pointer: &str) -> Result<u64, Error> {
        if pointer.len() > BODY_LIMIT {
            return Err(Error::TooLarge);
        }
        // Serialize borrowed fields directly. No JSON tree or duplicate
        // strings survive into the transport's high-water phase.
        let update = Update {
            document: local.document.digest(),
            percentage: local.whole_book_fraction,
            progress: pointer,
            device: (&self.identity.device).into(),
            device_id: (&self.identity.device_id).into(),
            timestamp: (self.identity.service == Service::BookOrbit).then_some(local.modified),
        };
        let payload = serde_json::to_vec(&update).map_err(|_| Error::InvalidLocal)?;
        let body = self.request(PROGRESS_PATH, Some(payload))?;
        let receipt: Receipt = serde_json::from_slice(&body).map_err(|_| Error::InvalidResponse)?;
        if receipt.document != local.document.0 {
            return Err(Error::WrongDocument);
        }
        Ok(receipt.timestamp)
    }
}
