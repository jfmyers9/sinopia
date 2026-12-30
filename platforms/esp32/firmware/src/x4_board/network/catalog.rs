//! Single-origin BookOrbit GET. Only catalog credentials enter this path.
use super::{Budget, Error, Result, http, with_operation};
use sinopia_esp32::x4::{
    connect::Form,
    daily::catalog::{DEVICE_EPUB_BYTES, MAX_FEED_BYTES, ROOT, valid_basic_credentials},
};

pub(super) struct Get<'a> {
    path: &'a str,
    user: &'a str,
    password: &'a str,
    epub: bool,
    pub(super) sink: &'a mut dyn FnMut(&[u8]) -> bool,
}

/// The sink receives provisional bytes. Commit a staged file only after
/// success (including TLS and station cleanup) and EPUB validation.
pub(in super::super) fn catalog(
    form: &Form,
    path: &str,
    epub: bool,
    budget: &Budget<'_>,
    login: &dyn Fn(&str),
    sink: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<()> {
    budget.check()?;
    let (ssid, wifi, origin, user, password) = form.fields();
    if !valid_path(path)
        || (form.public_catalog() && (!user.is_empty() || !password.is_empty()))
        || (!form.public_catalog() && !valid_basic_credentials(user, password))
        || user.len() > 256
        || password.len() > 512
        || user
            .bytes()
            .chain(password.bytes())
            .any(|b| !(32..=126).contains(&b))
    {
        return Err(Error::Offline);
    }
    #[cfg(not(feature = "x4-tailnet"))]
    {
        let _ = login;
        if form.uses_tailnet() {
            return Err(Error::Offline);
        }
    }
    let get = Get {
        path,
        user,
        password,
        epub,
        sink,
    };
    with_operation(
        ssid,
        wifi,
        origin,
        budget,
        #[cfg(feature = "x4-tailnet")]
        form.uses_tailnet().then_some(login),
        |op| op.catalog(get),
    )?
}

// Origin-form only. Keep path segments literal, so no interpretation of
// escaped separators or dot segments can change the authenticated scope.
fn valid_path(value: &str) -> bool {
    if value.len() > 2048 {
        return false;
    }
    let (path, query) = value.split_once('?').unwrap_or((value, ""));
    let Some(suffix) = path.strip_prefix(ROOT) else {
        return false;
    };
    let safe = |b: u8| b.is_ascii_alphanumeric() || b"-._~".contains(&b);
    if !suffix.is_empty() {
        let Some(rest) = suffix.strip_prefix('/') else {
            return false;
        };
        if rest
            .split_terminator('/')
            .any(|part| matches!(part, "" | "." | "..") || !part.bytes().all(safe))
        {
            return false;
        }
    }
    let mut bytes = query.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let mut hex = || bytes.next().and_then(|c| (c as char).to_digit(16));
            let (Some(a), Some(b)) = (hex(), hex()) else {
                return false;
            };
            if matches!(a * 16 + b, 0..=31 | 127) {
                return false;
            }
        } else if !safe(b) && !b"=&+,/:?@".contains(&b) {
            return false;
        }
    }
    true
}

impl Get<'_> {
    pub(super) fn limit(&self) -> usize {
        if self.epub {
            DEVICE_EPUB_BYTES
        } else {
            MAX_FEED_BYTES
        }
    }

    pub(super) fn send(
        &self,
        stream: &mut impl http::Stream,
        authority: &str,
        budget: &Budget<'_>,
    ) -> Result<()> {
        let accept = if self.epub {
            "application/epub+zip"
        } else {
            "application/atom+xml"
        };
        let mut header = Vec::new();
        // Validated path, DNS authority (<=259), encoded user:password
        // (<=1028), and fixed framing. No additional plaintext copy.
        header
            .try_reserve_exact(self.path.len() + authority.len() + 1280)
            .map_err(|_| Error::TooLarge)?;
        for part in [
            "GET ",
            self.path,
            " HTTP/1.1\r\nHost: ",
            authority,
            "\r\nAccept: ",
            accept,
            "\r\nAccept-Encoding: identity",
        ] {
            header.extend_from_slice(part.as_bytes());
        }
        if !self.user.is_empty() {
            header.extend_from_slice(b"\r\nAuthorization: Basic ");
            basic(&mut header, self.user, self.password);
        }
        header.extend_from_slice(b"\r\nConnection: close\r\n\r\n");
        let result = http::send(stream, &header, budget);
        header.fill(0);
        result
    }
}

// RFC 4648 standard alphabet and padding for HTTP Basic.
fn basic(out: &mut Vec<u8>, user: &str, password: &str) {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut input = user
        .bytes()
        .chain(std::iter::once(b':'))
        .chain(password.bytes());
    while let Some(a) = input.next() {
        let b = input.next();
        let c = input.next();
        let word = u32::from_be_bytes([0, a, b.unwrap_or(0), c.unwrap_or(0)]) as usize;
        out.push(TABLE[word >> 18]);
        out.push(TABLE[(word >> 12) & 63]);
        out.push(if b.is_some() {
            TABLE[(word >> 6) & 63]
        } else {
            b'='
        });
        out.push(if c.is_some() { TABLE[word & 63] } else { b'=' });
    }
}

#[cfg(test)]
mod tests;
