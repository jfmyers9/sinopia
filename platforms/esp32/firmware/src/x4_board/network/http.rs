//! Small HTTP/1.1 subset for a single progress request over verified TLS.
//! Require explicit framing. A closed or truncated TLS stream is never EOF
//! for a response until the declared length or final chunk has arrived.
use super::{Budget, Error, Response, Result, Target};
use sinopia_kosync::{BODY_LIMIT, HEADER_LIMIT, MAX_HEADERS};
use std::fmt::Write;

pub(super) trait Stream {
    fn write(&mut self, bytes: &[u8]) -> Result<usize>;
    fn read(&mut self, bytes: &mut [u8]) -> Result<usize>;
}

pub(super) fn exchange(
    stream: &mut impl Stream,
    target: &Target<'_>,
    budget: &Budget<'_>,
) -> Result<Response> {
    budget.check()?;
    let mut message = String::new();
    // Fixed fields, 32-byte digest and key, <=259-byte authority, <=256-byte user.
    message
        .try_reserve_exact(1024)
        .map_err(|_| Error::TooLarge)?;
    let request = &target.progress;
    let method = if request.put.is_some() { "PUT" } else { "GET" };
    write!(
        message,
        "{method} {} HTTP/1.1\r\nHost: {}\r\nAccept: {}\r\nX-Auth-User: {}\r\nX-Auth-Key: {}\r\n",
        request.path, target.authority, request.accept, request.user, request.key
    )
    .map_err(|_| Error::TooLarge)?;
    if let Some(body) = request.put {
        write!(
            message,
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        )
        .map_err(|_| Error::TooLarge)?;
    }
    message.push_str("Connection: close\r\n\r\n");
    send(stream, message.as_bytes(), budget)?;
    drop(message);
    if let Some(body) = request.put {
        send(stream, body, budget)?;
    }
    #[cfg(feature = "x4-tailnet")]
    if super::tailnet_host(target.host) {
        println!("X4 tunnel request-sent");
    }
    let mut reader = Reader {
        stream,
        budget,
        buffer: [0; 512],
        start: 0,
        end: 0,
        remaining: HEADER_LIMIT,
    };
    let response = reader.response()?;
    budget.check()?;
    Ok(response)
}

// Keep each TLS write small and check cancellation even for partial
// progress. Never restart a request after any error or missing receipt.
fn send(stream: &mut impl Stream, mut bytes: &[u8], budget: &Budget<'_>) -> Result<()> {
    while !bytes.is_empty() {
        budget.check()?;
        let chunk = &bytes[..bytes.len().min(1024)];
        let n = stream.write(chunk)?;
        if n == 0 || n > chunk.len() {
            return Err(Error::Offline);
        }
        bytes = &bytes[n..];
    }
    Ok(())
}

struct Reader<'a, S> {
    stream: &'a mut S,
    budget: &'a Budget<'a>,
    buffer: [u8; 512],
    start: usize,
    end: usize,
    remaining: usize,
}

impl<S: Stream> Reader<'_, S> {
    fn fill(&mut self) -> Result<()> {
        if self.start == self.end {
            self.budget.check()?;
            let n = self.stream.read(&mut self.buffer)?;
            self.budget.check()?;
            if n == 0 || n > self.buffer.len() {
                return Err(Error::Offline);
            }
            self.start = 0;
            self.end = n;
        }
        Ok(())
    }

    // Status, fields and chunk metadata share a single wire budget.
    fn line<'a>(&mut self, line: &'a mut Vec<u8>) -> Result<&'a str> {
        line.clear();
        loop {
            self.remaining = self.remaining.checked_sub(1).ok_or(Error::TooLarge)?;
            self.fill()?;
            let b = self.buffer[self.start];
            self.start += 1;
            if b == b'\n' {
                let text = line.strip_suffix(b"\r").ok_or(Error::Offline)?;
                if !text
                    .iter()
                    .all(|b| b.is_ascii_graphic() || matches!(b, b' ' | b'\t'))
                {
                    return Err(Error::Offline);
                }
                return std::str::from_utf8(text).map_err(|_| Error::Offline);
            }
            line.push(b);
        }
    }

    fn append(&mut self, body: &mut Vec<u8>, mut count: usize) -> Result<()> {
        if count > BODY_LIMIT - body.len() {
            return Err(Error::TooLarge);
        }
        while count > 0 {
            self.fill()?;
            let take = count.min(self.end - self.start);
            body.extend_from_slice(&self.buffer[self.start..self.start + take]);
            count -= take;
            self.start += take;
        }
        Ok(())
    }

    fn response(&mut self) -> Result<Response> {
        let mut line = Vec::new();
        line.try_reserve_exact(HEADER_LIMIT)
            .map_err(|_| Error::TooLarge)?;
        let status_line = self.line(&mut line)?;
        let mut words = status_line.split(' ');
        let version = words.next();
        let code = words.next().ok_or(Error::Offline)?;
        if !matches!(version, Some("HTTP/1.1" | "HTTP/1.0"))
            || code.len() != 3
            || !code.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(Error::Offline);
        }
        let status = code.parse::<u16>().map_err(|_| Error::Offline)?;
        if !matches!(status, 200..=299 | 400..=599) {
            return Err(Error::Offline);
        }
        let mut length = None;
        let mut chunked = false;
        for n in 0..=MAX_HEADERS {
            let header = self.line(&mut line)?;
            if header.is_empty() {
                break;
            }
            if n == MAX_HEADERS {
                return Err(Error::TooLarge);
            }
            let (name, value) = header.split_once(':').ok_or(Error::Offline)?;
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return Err(Error::Offline);
            }
            let value = value.trim();
            if name.eq_ignore_ascii_case("content-length") {
                if length.is_some()
                    || chunked
                    || value.is_empty()
                    || !value.bytes().all(|b| b.is_ascii_digit())
                {
                    return Err(Error::Offline);
                }
                length = Some(value.parse::<usize>().map_err(|_| Error::TooLarge)?);
            } else if name.eq_ignore_ascii_case("transfer-encoding") {
                if length.is_some() || chunked || !value.eq_ignore_ascii_case("chunked") {
                    return Err(Error::Offline);
                }
                chunked = true;
            } else if name.eq_ignore_ascii_case("content-encoding")
                && !value.eq_ignore_ascii_case("identity")
            {
                return Err(Error::Offline);
            }
        }
        let mut body = Vec::new();
        let capacity = length.unwrap_or(BODY_LIMIT);
        if capacity > BODY_LIMIT {
            return Err(Error::TooLarge);
        }
        body.try_reserve_exact(capacity)
            .map_err(|_| Error::TooLarge)?;
        if let Some(n) = length {
            self.append(&mut body, n)?;
        } else if chunked {
            loop {
                let text = self.line(&mut line)?;
                if text.is_empty() || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(Error::Offline);
                }
                let size = usize::from_str_radix(text, 16).map_err(|_| Error::TooLarge)?;
                self.append(&mut body, size)?;
                if !self.line(&mut line)?.is_empty() {
                    return Err(Error::Offline);
                }
                if size == 0 {
                    break;
                }
            }
        } else {
            return Err(Error::Offline);
        }
        // Wire client only consumes the status and body. Never retain cookies.
        Ok(Response {
            status,
            headers: Vec::new(),
            body,
        })
    }
}
