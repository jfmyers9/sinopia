//! Host adapter boundary. Only a literal loopback origin can be constructed.
use crate::{Document, Error, Local};
use serde::Deserialize;
use serde_json::json;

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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Service {
    KoSync,
    BookOrbit,
}

pub struct Client<S> {
    sender: S,
    service: Service,
    base: String,
    headers: Headers,
    device: String,
    device_id: String,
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
    !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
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
        let (prefix, accept) = match service {
            Service::KoSync => ("", "application/vnd.koreader.v1+json"),
            Service::BookOrbit => ("/api/v1/koreader", "application/json"),
        };
        Ok(Self {
            sender,
            service,
            base: format!("http://127.0.0.1:{port}{prefix}"),
            headers: vec![
                ("accept".into(), accept.into()),
                ("x-auth-user".into(), username.into()),
                ("x-auth-key".into(), format!("{:x}", md5::compute(password))),
            ],
            device: device.into(),
            device_id: device_id.into(),
        })
    }

    fn request(&mut self, path: &str, payload: Option<Vec<u8>>) -> Result<Vec<u8>, Error> {
        let mut headers = self.headers.clone();
        let method = if payload.is_some() {
            headers.push(("content-type".into(), "application/json".into()));
            "PUT"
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
                url: format!("{}{path}", self.base),
                headers,
                body,
            })
            .map_err(Error::Transport)?;
        match response.status {
            200 => (),
            401 | 403 => return Err(Error::Credentials),
            409 | 412 => return Err(Error::Changed),
            202 => return Err(Error::Pending),
            code => return Err(Error::Http(code)),
        }
        if response.body.len() > BODY_LIMIT
            || response.headers.len() > MAX_HEADERS
            || response
                .headers
                .iter()
                .map(|(k, v)| k.len() + v.len())
                .sum::<usize>()
                > HEADER_LIMIT
        {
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
        let body = self.request(&format!("/syncs/progress/{}", document.0), None)?;
        // Only an empty object denotes an empty record. A 404 or malformed
        // success must never unlock a first write.
        let value: serde_json::Value =
            serde_json::from_slice(&body).map_err(|_| Error::InvalidResponse)?;
        if value.as_object().is_some_and(|obj| obj.is_empty()) {
            return Ok(None);
        }
        let remote: Remote = serde_json::from_slice(&body).map_err(|_| Error::InvalidResponse)?;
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
        let mut value = json!({
            "document": local.document.0,
            "percentage": local.whole_book_fraction,
            "progress": pointer,
            "device": self.device,
            "device_id": self.device_id,
        });
        if self.service == Service::BookOrbit {
            value["timestamp"] = json!(local.modified);
        }
        let body = self.request("/syncs/progress", Some(value.to_string().into_bytes()))?;
        let receipt: Receipt = serde_json::from_slice(&body).map_err(|_| Error::InvalidResponse)?;
        if receipt.document != local.document.0 {
            return Err(Error::WrongDocument);
        }
        Ok(receipt.timestamp)
    }
}
