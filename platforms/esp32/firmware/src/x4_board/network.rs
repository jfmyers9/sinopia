//! One explicit, read-only BookOrbit progress check. No arbitrary URLs,
//! proxy, redirect, retry or ambient credentials. The worker owns all I/O.
use sinopia_esp32::x4::connect::Networks;
use sinopia_kosync::{Request, Response, TransportError as Error};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod http;
#[cfg(not(test))]
#[allow(unsafe_code)]
mod idf;
#[cfg(feature = "x4-tailnet")]
#[allow(unsafe_code)]
mod native;
#[cfg(test)]
mod tests;
#[cfg(any(test, feature = "x4-tailnet"))]
mod tunnel;

type Result<T> = std::result::Result<T, Error>;

struct Budget<'a> {
    deadline: std::cell::Cell<Instant>,
    cancelled: &'a dyn Fn() -> bool,
}

impl<'a> Budget<'a> {
    const OPERATION: Duration = Duration::from_secs(40);

    fn new(cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            deadline: std::cell::Cell::new(Instant::now() + Self::OPERATION),
            cancelled,
        }
    }

    fn check(&self) -> Result<()> {
        if (self.cancelled)() {
            Err(Error::Cancelled)
        } else if Instant::now() >= self.deadline.get() {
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
    let (authority, host, port) = sinopia_esp32::x4::connect::parse_origin(origin)?;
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
    fn discover(&mut self, budget: &Budget<'_>) -> Result<Networks>;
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

/// Scanning is a separate operation. It never loads credentials, associates
/// with an AP, sets the clock or starts a Tailscale session.
pub(super) fn scan(cancelled: &dyn Fn() -> bool) -> Result<Networks> {
    let budget = Budget::new(cancelled);
    budget
        .deadline
        .set(Instant::now() + Duration::from_secs(12));
    backend::scan(&budget)
}

fn with_scanner(station: &mut impl Station, budget: &Budget<'_>) -> Result<Networks> {
    budget.check()?;
    let result = station.discover(budget);
    let cleanup = station.close();
    budget.check()?;
    cleanup?;
    result
}

/// Associate and wait for an address only. No DNS, time, TLS or account use.
pub(super) fn check_wifi(ssid: &str, password: &str, cancelled: &dyn Fn() -> bool) -> Result<()> {
    let budget = Budget::new(cancelled);
    backend::run(ssid, password, &budget, || Ok(()))
}

#[cfg(not(test))]
use idf as backend;
#[cfg(test)]
use tests as backend;

fn preflight<'a>(origin: &'a str, request: &'a Request, budget: &Budget<'_>) -> Result<Target<'a>> {
    budget.check()?;
    let target = target(origin, request).ok_or(Error::Offline)?;
    if !valid_clock(SystemTime::now()) {
        return Err(Error::Offline);
    }
    Ok(target)
}

fn tailnet_host(host: &str) -> bool {
    let mut labels = host.rsplit('.');
    matches!((labels.next(), labels.next()), (Some(net), Some(ts))
        if net.eq_ignore_ascii_case("net") && ts.eq_ignore_ascii_case("ts"))
}

#[cfg(any(test, not(feature = "x4-tailnet")))]
pub(super) fn fetch(
    ssid: &str,
    password: &str,
    origin: &str,
    request: Request,
    cancelled: &dyn Fn() -> bool,
) -> Result<Response> {
    let budget = Budget::new(cancelled);
    let target = preflight(origin, &request, &budget)?;
    // Neither a DNS answer nor a valid public certificate establishes
    // tailnet membership. Reject these destinations before association.
    if tailnet_host(target.host) {
        return Err(Error::Offline);
    }
    backend::run(ssid, password, &budget, || backend::get(&target, &budget))
}

/// One manual comparison. The form pins both the original TLS name and
/// the address inside the tunnel. Never retry via the ordinary transport.
#[cfg(feature = "x4-tailnet")]
pub(super) fn fetch_tailnet(
    ssid: &str,
    password: &str,
    origin: &str,
    peer: std::net::Ipv4Addr,
    request: Request,
    cancelled: &dyn Fn() -> bool,
    login: &dyn Fn(&str),
) -> Result<Response> {
    let budget = Budget::new(cancelled);
    let mut provider = native::Native::new(&budget, login);
    // One-use upper bound. The provider also checks live authorization
    // throughout the exchange, including each pending stream operation.
    let expires = SystemTime::now()
        .checked_add(Budget::OPERATION * 2 + native::APPROVAL)
        .ok_or(Error::Offline)?;
    let pin = tunnel::Pin {
        origin,
        address: peer,
        expires,
    };
    pin.fetch(&mut provider, ssid, password, origin, request, &budget)
}
