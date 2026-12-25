//! Bounded KOSync/BookOrbit HTTP sender over Desktop's pinned networking client.
//! Only allowlisted protocol routes and headers can leave the host.

use super::{Cancellation, Client, Error, Limits, MAX_URL, Url, http};
use sinopia_kosync::{self as sync, Sender, TransportError};
use std::net::SocketAddr;

const PLACEHOLDER: &str = "http://127.0.0.1:1";
const BOOKORBIT_PREFIX: &str = "/api/v1/koreader";

const LIMITS: Limits = Limits {
    request_bytes: sync::BODY_LIMIT,
    response_bytes: sync::BODY_LIMIT,
    ..Limits::SYNC
};

/// Build a pinned KOSync or BookOrbit sender for `Client::loopback(..., 1, ...)`.
/// Rejects invalid origins, redirects, routes for the other protocol, unknown
/// routes and non-protocol headers.
pub fn sender(
    origin: &str,
    service: sync::Service,
    cancel: Cancellation,
) -> Result<impl Sender + use<>, Error> {
    let origin = parse_origin(origin)?;
    let client = Client::default();
    Ok(Transport {
        origin,
        service,
        client,
        cancel,
    })
}

struct Transport {
    origin: String,
    service: sync::Service,
    client: Client,
    cancel: Cancellation,
}

fn parse_origin(input: &str) -> Result<String, Error> {
    if input.len() > MAX_URL || input.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(Error::InvalidUrl);
    }
    let (scheme, authority) = input
        .strip_suffix('/')
        .unwrap_or(input)
        .split_once("://")
        .ok_or(Error::InvalidUrl)?;
    if authority.is_empty()
        || authority.contains(['/', '\\', '?', '#', '@', '%'])
        || authority.ends_with(':')
    {
        return Err(Error::InvalidUrl);
    }
    let url = Url::parse(input).map_err(|_| Error::InvalidUrl)?;
    let allowed = scheme.eq_ignore_ascii_case("https")
        || (scheme.eq_ignore_ascii_case("http")
            && authority
                .parse::<SocketAddr>()
                .is_ok_and(|addr| addr.ip().is_loopback()));
    if !allowed || !url.has_host() || url.port() == Some(0) || url.as_str().len() > MAX_URL {
        return Err(Error::InvalidUrl);
    }
    Ok(url.origin().ascii_serialization())
}

fn route(request: &sync::Request, service: sync::Service) -> Result<&str, Error> {
    let path = request
        .url
        .strip_prefix(PLACEHOLDER)
        .ok_or(Error::InvalidUrl)?;
    let suffix = match service {
        sync::Service::KoSync => path,
        sync::Service::BookOrbit => path
            .strip_prefix(BOOKORBIT_PREFIX)
            .ok_or(Error::InvalidRequest)?,
    };
    let valid = match request.method {
        "GET" if request.body.is_empty() => {
            suffix == "/users/auth"
                || suffix.strip_prefix("/syncs/progress/").is_some_and(|id| {
                    id.len() == 32
                        && id
                            .bytes()
                            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                })
        }
        "PUT" => suffix == "/syncs/progress",
        _ => false,
    };
    valid.then_some(path).ok_or(Error::InvalidRequest)
}

fn check_headers(sizes: impl Iterator<Item = usize>) -> Result<(), Error> {
    let mut remaining = sync::HEADER_LIMIT;
    for (index, size) in sizes.enumerate() {
        if index >= sync::MAX_HEADERS || size > remaining {
            return Err(Error::TooLarge);
        }
        remaining -= size;
    }
    Ok(())
}

impl Transport {
    fn exchange(&mut self, request: sync::Request) -> Result<sync::Response, Error> {
        if request.body.len() > sync::BODY_LIMIT {
            return Err(Error::TooLarge);
        }
        let url = format!("{}{}", self.origin, route(&request, self.service)?);
        check_headers(
            request
                .headers
                .iter()
                .map(|(key, value)| key.len() + value.len()),
        )?;
        let mut outgoing = http::Request::builder()
            .method(request.method)
            .uri(url)
            .body(request.body)
            .map_err(|_| Error::InvalidRequest)?;
        for (name, value) in request.headers {
            // Only protocol headers belong on this client. Never forward a
            // supplied Host, OPDS Authorization or cookie.
            let name =
                http::HeaderName::from_bytes(name.as_bytes()).map_err(|_| Error::InvalidRequest)?;
            if !matches!(
                name.as_str(),
                "accept" | "content-type" | "x-auth-user" | "x-auth-key"
            ) {
                return Err(Error::InvalidRequest);
            }
            let value = http::HeaderValue::from_bytes(value.as_bytes())
                .map_err(|_| Error::InvalidRequest)?;
            if outgoing.headers_mut().insert(name, value).is_some() {
                return Err(Error::InvalidRequest);
            }
        }
        let response =
            self.client
                .send_checked(outgoing, LIMITS, &self.cancel, |status, headers| {
                    if status.is_redirection() {
                        return Err(Error::Redirect);
                    }
                    check_headers(
                        headers
                            .iter()
                            .map(|(name, value)| name.as_str().len() + value.len()),
                    )
                })?;
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                let value = value.to_str().map_err(|_| Error::Http)?;
                Ok((name.to_string(), value.to_owned()))
            })
            .collect::<Result<_, Error>>()?;
        Ok(sync::Response {
            status: response.status().as_u16(),
            headers,
            body: response.into_body(),
        })
    }
}

impl Sender for Transport {
    fn send(&mut self, request: sync::Request) -> Result<sync::Response, TransportError> {
        self.exchange(request).map_err(|error| match error {
            Error::TooLarge => TransportError::TooLarge,
            Error::Cancelled => TransportError::Cancelled,
            Error::Timeout => TransportError::Timeout,
            _ => TransportError::Offline,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(method: &'static str, path: &str, body: Vec<u8>) -> sync::Request {
        sync::Request {
            method,
            url: format!("{PLACEHOLDER}{path}"),
            headers: Vec::new(),
            body,
        }
    }

    #[test]
    fn route_allowlisting_enforces_selected_service() {
        let digest = "0123456789abcdef0123456789abcdef";
        let kosync_progress = format!("/syncs/progress/{digest}");
        let bookorbit_progress = format!("/api/v1/koreader/syncs/progress/{digest}");

        // Standard KOSync routes accepted only for Service::KoSync.
        for (method, path, body) in [
            ("GET", "/users/auth", Vec::new()),
            ("GET", kosync_progress.as_str(), Vec::new()),
            ("PUT", "/syncs/progress", b"{}".to_vec()),
        ] {
            let r = req(method, path, body);
            assert_eq!(route(&r, sync::Service::KoSync).unwrap(), path);
            assert!(route(&r, sync::Service::BookOrbit).is_err());
        }

        // BookOrbit routes accepted only for Service::BookOrbit.
        for (method, path, body) in [
            ("GET", "/api/v1/koreader/users/auth", Vec::new()),
            ("GET", bookorbit_progress.as_str(), Vec::new()),
            ("PUT", "/api/v1/koreader/syncs/progress", b"{}".to_vec()),
        ] {
            let r = req(method, path, body);
            assert_eq!(route(&r, sync::Service::BookOrbit).unwrap(), path);
            assert!(route(&r, sync::Service::KoSync).is_err());
        }

        // Unknown routes, uppercase hex, GET with body, or DELETE are always rejected.
        for (method, path, body) in [
            ("GET", "/users/create", Vec::new()),
            (
                "GET",
                "/syncs/progress/0123456789ABCDEF0123456789abcdef",
                Vec::new(),
            ),
            ("GET", "/syncs/progress/short", Vec::new()),
            ("GET", "/users/auth", b"extra".to_vec()),
            ("DELETE", "/syncs/progress", Vec::new()),
            ("POST", "/users/auth", Vec::new()),
        ] {
            let r = req(method, path, body);
            assert!(route(&r, sync::Service::KoSync).is_err());
            assert!(route(&r, sync::Service::BookOrbit).is_err());
        }
    }
}
