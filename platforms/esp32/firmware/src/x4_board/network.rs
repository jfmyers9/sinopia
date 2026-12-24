//! One explicit, read-only BookOrbit progress check. No arbitrary URLs,
//! proxy, redirect, retry or ambient credentials. The worker owns all I/O.
use sinopia_kosync::{Request, Response, TransportError as Error};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod http;
#[cfg(not(test))]
#[allow(unsafe_code)]
mod idf;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Error>;

struct Budget<'a> {
    start: Instant,
    cancelled: &'a dyn Fn() -> bool,
}

impl Budget<'_> {
    fn check(&self) -> Result<()> {
        if (self.cancelled)() {
            Err(Error::Cancelled)
        } else if self.start.elapsed() >= Duration::from_secs(40) {
            Err(Error::Timeout)
        } else {
            Ok(())
        }
    }
}

struct Target<'a> {
    host: &'a str,
    authority: &'a str,
    port: u16,
    document: &'a str,
    user: &'a str,
    key: &'a str,
}

fn digest(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn target<'a>(origin: &'a str, request: &'a Request) -> Option<Target<'a>> {
    if origin.len() > 268 {
        return None;
    }
    let authority = origin.strip_prefix("https://")?;
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    let (host, port) = match authority.split_once(':') {
        Some((host, port))
            if !port.starts_with('0')
                && port.len() <= 5
                && port.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (host, port.parse().ok()?)
        }
        Some(_) => return None,
        None => (authority, 443),
    };
    // DNS names only. Reject userinfo, paths, escaped separators, numeric
    // hosts, empty labels and ambiguous alternate address spellings.
    if host.len() > 253
        || !host.contains('.')
        || !host
            .rsplit('.')
            .next()?
            .bytes()
            .all(|b| b.is_ascii_alphabetic())
        || host.split('.').any(|label| {
            !(1..=63).contains(&label.len())
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    let document = request
        .url
        .strip_prefix("http://127.0.0.1:1/api/v1/koreader/syncs/progress/")?;
    let [(accept, json), (username, user), (auth, key)] = request.headers.as_slice() else {
        return None;
    };
    if request.method != "GET"
        || !request.body.is_empty()
        || !digest(document)
        || accept != "accept"
        || json != "application/json"
        || username != "x-auth-user"
        || auth != "x-auth-key"
        || !digest(key)
        || user.len() > 256
        || user.trim().is_empty()
        || user.chars().any(char::is_control)
    {
        return None;
    }
    Some(Target {
        host,
        authority,
        port,
        document,
        user,
        key,
    })
}

// The caller sets the system clock from confirmed UTC. Reject an unset
// epoch before starting the radio. Certificate dates are enforced by TLS.
fn valid_clock(now: SystemTime) -> bool {
    now.duration_since(UNIX_EPOCH)
        .is_ok_and(|d| (1_704_067_200..4_102_444_800).contains(&d.as_secs()))
}

trait Station {
    fn start(&mut self, ssid: &str, password: &str, budget: &Budget<'_>) -> Result<()>;
    fn close(&mut self) -> Result<()>;
}

fn with_station<T>(
    station: &mut impl Station,
    ssid: &str,
    password: &str,
    budget: &Budget<'_>,
    operation: impl FnOnce() -> Result<T>,
) -> Result<T> {
    budget.check()?;
    if !(1..=32).contains(&ssid.len())
        || !(8..=63).contains(&password.len())
        || ssid.contains('\0')
        || password.contains('\0')
    {
        return Err(Error::Offline);
    }
    let result = (|| {
        station.start(ssid, password, budget)?;
        budget.check()?;
        operation()
    })();
    let cleanup = station.close();
    budget.check()?;
    cleanup?;
    result
}

/// Associate and wait for an address only. No DNS, time, TLS or account use.
pub(super) fn check_wifi(ssid: &str, password: &str, cancelled: &dyn Fn() -> bool) -> Result<()> {
    let budget = Budget {
        start: Instant::now(),
        cancelled,
    };
    backend::run(ssid, password, &budget, || Ok(()))
}

#[cfg(not(test))]
use idf as backend;
#[cfg(test)]
use tests as backend;

pub(super) fn fetch(
    ssid: &str,
    password: &str,
    origin: &str,
    request: Request,
    cancelled: &dyn Fn() -> bool,
) -> Result<Response> {
    let budget = Budget {
        start: Instant::now(),
        cancelled,
    };
    budget.check()?;
    let target = target(origin, &request).ok_or(Error::Offline)?;
    if !valid_clock(SystemTime::now()) {
        return Err(Error::Offline);
    }
    backend::run(ssid, password, &budget, || backend::get(&target, &budget))
}
