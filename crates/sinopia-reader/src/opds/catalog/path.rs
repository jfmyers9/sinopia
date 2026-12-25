//! Resolve only HTTP request targets. The caller supplies the pinned origin.
use super::{Error, MAX_PATH_BYTES, Result, String};

const ROOT: &str = "/api/v1/opds";

pub(super) fn valid(path: &str) -> bool {
    if path.len() > MAX_PATH_BYTES || !path.is_ascii() {
        return false;
    }
    let (route, query) = path.split_once('?').unwrap_or((path, ""));
    (route == ROOT || route.strip_prefix(ROOT).is_some_and(|s| s.starts_with('/')))
        && !route.contains("//")
        && !route.split('/').any(|part| matches!(part, "." | ".."))
        && safe(route, false)
        && safe(query, true)
}

// Validate one escaped UTF-8 scalar, including against overlong encodings
// of reserved delimiters. Keep the original escapes in the request.
fn escape(bytes: &mut core::str::Bytes<'_>) -> Option<char> {
    fn byte(bytes: &mut core::str::Bytes<'_>) -> Option<u8> {
        let mut digit = || char::from(bytes.next()?).to_digit(16);
        Some((16 * digit()? + digit()?) as u8)
    }
    let mut buf = [0; 4];
    buf[0] = byte(bytes)?;
    let len = match buf[0] {
        0..=127 => return Some(char::from(buf[0])),
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    for octet in &mut buf[1..len] {
        if bytes.next()? != b'%' {
            return None;
        }
        *octet = byte(bytes)?;
    }
    core::str::from_utf8(&buf[..len]).ok()?.chars().next()
}

fn safe(value: &str, query: bool) -> bool {
    let mut bytes = value.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'%' => {
                let Some(ch) = escape(&mut bytes) else {
                    return false;
                };
                // Reject escaped controls, separators, dot segments and
                // double escaping before any server-side decoding.
                if ch.is_control()
                    || matches!(ch, '%' | '\\')
                    || (!query
                        && ch.is_ascii()
                        && !ch.is_ascii_alphanumeric()
                        && !matches!(ch, '-' | '_' | '~' | ' '))
                {
                    return false;
                }
            }
            b'/' | b'.' | b'_' | b'-' | b'~' | b'+' => (),
            b'=' | b'&' | b'?' | b',' | b':' | b'@' | b';' if query => (),
            _ if b.is_ascii_alphanumeric() => (),
            _ => return false,
        }
    }
    true
}

pub(super) fn resolve(current: &str, href: &str) -> Result<Option<String>> {
    let base = current.split_once('?').map_or(current, |(route, _)| route);
    let (prefix, suffix) = if href.starts_with('/') {
        ("", href)
    } else if href.starts_with('?') {
        (base, href)
    } else {
        let directory = base.rfind('/').ok_or(Error::InvalidPath)?;
        (&base[..=directory], href.strip_prefix("./").unwrap_or(href))
    };
    if suffix.is_empty() {
        return Ok(None);
    }
    let len = prefix.len() + suffix.len();
    if len > MAX_PATH_BYTES {
        return Err(Error::Limit);
    }
    let mut path = String::new();
    path.try_reserve_exact(len).map_err(|_| Error::Limit)?;
    path.push_str(prefix);
    path.push_str(suffix);
    Ok(valid(&path).then_some(path))
}
