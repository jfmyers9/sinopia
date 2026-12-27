//! A fixed numeric CSV, never a remote path or console transcript.
use super::{Error, Link, Result, STEP, Session};

const HEADER: &str = "elapsed_ms,event,a,b,c,d\n";

fn number(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u32>().is_ok()
}

fn valid(csv: &[u8]) -> bool {
    let Some(body) = std::str::from_utf8(csv)
        .ok()
        .and_then(|s| s.strip_prefix(HEADER))
    else {
        return false;
    };
    if !csv.ends_with(b"\n") {
        return false;
    }
    body.split_terminator('\n').enumerate().all(|(i, line)| {
        let mut fields = line.split(',');
        i < 256
            && fields.next().is_some_and(number)
            && matches!(
                fields.next(),
                Some(
                    "Boot"
                        | "Battery"
                        | "Turn"
                        | "Touch"
                        | "Memory"
                        | "SaveFailed"
                        | "Cover"
                        | "Recording"
                )
            )
            && (0..4).all(|_| fields.next().is_some_and(number))
            && fields.next().is_none()
    })
}

fn lower_hex(s: &str) -> bool {
    s.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
}

fn receive<L: Link>(session: &mut Session<'_, L>) -> Result<Vec<u8>> {
    let (size, crc) = session.exchange("EXPORT", STEP, |reply| {
        let (size, crc) = reply
            .strip_prefix("CSV ")
            .and_then(|s| s.split_once(' '))
            .ok_or(Error::Protocol)?;
        if !number(size) || crc.len() != 8 || !lower_hex(crc) {
            return Err(Error::Protocol);
        }
        let size = size.parse::<usize>().map_err(|_| Error::Protocol)?;
        if !(HEADER.len()..=32768).contains(&size) {
            return Err(Error::Protocol);
        }
        Ok((
            size,
            u32::from_str_radix(crc, 16).map_err(|_| Error::Protocol)?,
        ))
    })?;
    let mut csv = Vec::new();
    csv.try_reserve_exact(size).map_err(|_| Error::Protocol)?;
    while csv.len() < size {
        let offset = csv.len();
        session.exchange(&format!("READ {offset}"), STEP, |reply| {
            let hex = reply
                .strip_prefix(&format!("D {offset} "))
                .ok_or(Error::Protocol)?;
            if hex.len() != 2 * (size - offset).min(16) || !lower_hex(hex) {
                return Err(Error::Protocol);
            }
            for i in (0..hex.len()).step_by(2) {
                csv.push(u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| Error::Protocol)?);
            }
            Ok(())
        })?;
    }
    if crc32fast::hash(&csv) != crc || !valid(&csv) {
        return Err(Error::Protocol);
    }
    session.request(&format!("END {crc:08x}"), "OK", STEP)?;
    Ok(csv)
}

pub(in crate::usb) fn export(
    link: &mut impl Link,
    tag: u64,
    stop: &dyn Fn() -> bool,
) -> Result<Vec<u8>> {
    let mut session = Session::new(link, tag, stop);
    let result = receive(&mut session);
    session.abort_on_failure(result)
}
