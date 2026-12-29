//! Convert dictionary HTML to inert reader text in place. Keep paragraph,
//! list and line breaks. Never load link targets, media or external styles.
use super::{Definition, Result};
use alloc::vec::Vec;

fn entity(bytes: &[u8]) -> Option<(char, usize)> {
    let n = bytes.iter().take(18).position(|b| *b == b';')?;
    let key = core::str::from_utf8(&bytes[1..n]).ok()?;
    let c = match key {
        "amp" => '&',
        "quot" => '"',
        "apos" => '\'',
        "lt" => '<',
        "gt" => '>',
        "nbsp" | "thinsp" | "emsp" | "ensp" => ' ',
        "mdash" => '—',
        "ndash" => '–',
        "bull" => '•',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        _ => {
            let number = key.strip_prefix('#')?;
            let n = if let Some(hex) = number.strip_prefix(['x', 'X']) {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                number.parse().ok()?
            };
            char::from_u32(n).filter(|c| !c.is_control())?
        }
    };
    Some((c, n + 1))
}

fn tag_len(bytes: &[u8]) -> Option<usize> {
    if bytes.starts_with(b"<!--") {
        return bytes.windows(3).position(|w| w == b"-->").map(|i| i + 3);
    }
    let mut quote = None;
    for (i, &ch) in bytes.iter().enumerate().skip(1) {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else if matches!(ch, b'\'' | b'"') {
            quote = Some(ch);
        } else if ch == b'>' {
            return Some(i + 1);
        }
    }
    None
}

pub(super) fn normalize(bytes: &mut Vec<u8>) -> Result<()> {
    core::str::from_utf8(bytes).map_err(|_| Definition)?;
    let (mut src, mut dst) = (0, 0);
    let mut hidden: Option<&[u8]> = None;
    let mut pending = None;
    while src < bytes.len() {
        let rest = &bytes[src..];
        if rest[0] == b'<'
            && rest
                .get(1)
                .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, b'/' | b'!'))
        {
            let len = tag_len(rest).ok_or(Definition)?;
            let close = rest[1] == b'/';
            let name = rest[1 + usize::from(close)..len - 1]
                .split(|b| b.is_ascii_whitespace() || *b == b'/')
                .next()
                .unwrap_or_default();
            if let Some(tag) = hidden {
                if close && name.eq_ignore_ascii_case(tag) {
                    hidden = None;
                }
            } else if !close && name.eq_ignore_ascii_case(b"script") {
                hidden = Some(b"script");
            } else if !close && name.eq_ignore_ascii_case(b"style") {
                hidden = Some(b"style");
            } else if [
                "br",
                "p",
                "div",
                "li",
                "dt",
                "dd",
                "tr",
                "hr",
                "h1",
                "h2",
                "h3",
                "blockquote",
            ]
            .iter()
            .any(|s| name.eq_ignore_ascii_case(s.as_bytes()))
            {
                pending = Some(b'\n');
            }
            src += len;
            continue;
        }
        if hidden.is_some() {
            src += 1;
            continue;
        }
        let decoded = if rest[0] == b'&' { entity(rest) } else { None };
        if rest[0].is_ascii_whitespace() || decoded.is_some_and(|(c, _)| c.is_whitespace()) {
            pending.get_or_insert(b' ');
            src += decoded.map_or(1, |(_, n)| n);
            continue;
        }
        if let Some(c) = pending.take()
            && dst > 0
        {
            bytes[dst] = c;
            dst += 1;
        }
        if let Some((c, n)) = decoded {
            dst += c.encode_utf8(&mut bytes[dst..dst + c.len_utf8()]).len();
            src += n;
        } else {
            bytes[dst] = bytes[src];
            dst += 1;
            src += 1;
        }
    }
    bytes.truncate(dst);
    Ok(())
}
