//! One explicit KOReader progress request. No arbitrary URLs,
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

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Stage {
    Network,
    Clock,
    #[cfg(feature = "x4-tailnet")]
    Peer,
    #[cfg(feature = "x4-tailnet")]
    Tailnet(sinopia_esp32::x4::daily::Outcome),
}

pub(super) struct Budget<'a> {
    pub(super) stage: std::cell::Cell<Stage>,
    deadline: std::cell::Cell<Instant>,
    cancelled: &'a dyn Fn() -> bool,
}

impl<'a> Budget<'a> {
    const OPERATION: Duration = Duration::from_secs(40);

    pub(super) fn new(cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            stage: std::cell::Cell::new(Stage::Network),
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
    progress: Progress<'a>,
}

/// The worker checks the chosen service and confirmation. Validate once
/// before radio setup and keep borrowing that exact request through TLS.
struct Progress<'a> {
    path: &'a str,
    accept: &'a str,
    #[cfg(test)]
    document: &'a str,
    user: &'a str,
    key: &'a str,
    put: Option<&'a [u8]>,
}

impl<'a> Progress<'a> {
    fn target(self, origin: &'a str) -> Result<Target<'a>> {
        let (authority, host, port) =
            sinopia_esp32::x4::connect::parse_origin(origin).ok_or(Error::Offline)?;
        Ok(Target {
            host,
            authority,
            port,
            progress: self,
        })
    }
}

#[cfg(not(test))]
pub(super) fn seed_clock(utc: Option<u32>) {
    if valid_clock(SystemTime::now()) {
        println!("X4 clock already-set");
    } else if utc
        .is_some_and(|seconds| idf::set_time(seconds).is_ok() && valid_clock(SystemTime::now()))
    {
        println!("X4 clock rtc-ready");
    } else {
        println!("X4 clock rtc-unavailable");
    }
}

#[cfg(not(test))]
pub(super) fn take_network_time() -> Option<u32> {
    idf::take_network_time()
}

#[cfg(not(test))]
pub(super) fn profile_device() -> Option<[u8; 6]> {
    idf::profile_device()
}

fn clock(budget: &Budget<'_>) -> Result<()> {
    budget.stage.set(Stage::Clock);
    backend::ensure_clock(budget)?;
    budget.check()?;
    if !valid_clock(SystemTime::now()) {
        return Err(Error::Offline);
    }
    budget.stage.set(Stage::Network);
    Ok(())
}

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

fn preflight<'a>(request: &'a Request, budget: &Budget<'_>) -> Result<Progress<'a>> {
    budget.check()?;
    if request.body.len() > sinopia_kosync::BODY_LIMIT {
        return Err(Error::TooLarge);
    }
    let (checked, put) = match request.method {
        "GET" => (sinopia_kosync::progress_request(request), None),
        "PUT" => (
            sinopia_kosync::progress_put(request),
            Some(request.body.as_slice()),
        ),
        _ => return Err(Error::Offline),
    };
    let (_, _document) = checked.ok_or(Error::Offline)?;
    // The protocol validator checks the entire port-1 path, media type
    // and exact header list. No caller-supplied framing is forwarded.
    let path = request
        .url
        .strip_prefix("http://127.0.0.1:1")
        .ok_or(Error::Offline)?;
    Ok(Progress {
        path,
        accept: &request.headers[0].1,
        #[cfg(test)]
        document: _document,
        user: &request.headers[1].1,
        key: &request.headers[2].1,
        put,
    })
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
    budget: &Budget<'_>,
) -> Result<Response> {
    let target = preflight(&request, budget)?.target(origin)?;
    if tailnet_host(target.host) {
        return Err(Error::Offline);
    }
    backend::run(ssid, password, budget, || {
        clock(budget)?;
        backend::send(&target, budget)
    })
}

/// Resolve only against the authenticated map. Preserve an explicit port
/// when expanding a short label for TLS and HTTP. No station DNS fallback.
#[cfg(feature = "x4-tailnet")]
pub(super) fn fetch_tailnet(
    ssid: &str,
    password: &str,
    origin: &str,
    request: Request,
    budget: &Budget<'_>,
    login: &dyn Fn(&str),
) -> Result<Response> {
    use sinopia_esp32::x4::connect::parse_tailnet;
    use tunnel::Provider;
    let progress = preflight(&request, budget)?;
    let (authority, query, port) = parse_tailnet(origin).ok_or(Error::Offline)?;
    backend::run(ssid, password, budget, || {
        clock(budget)?;
        let mut provider = native::Native::new(budget, login);
        let result = (|| {
            let mut buf = [0u8; 254];
            let (address, name) = provider.resolve(query, &mut buf)?;
            let mut resolved = String::new();
            resolved
                .try_reserve_exact(268)
                .map_err(|_| Error::TooLarge)?;
            resolved.push_str("https://");
            resolved.push_str(name);
            resolved.push_str(&authority[query.len()..]);
            let target = progress.target(&resolved)?;
            // A peer-map result must be a bare DNS name. Parsing it as an
            // authority alone could let a substituted port change the peer.
            if target.host != name
                || target.port != port
                || !query.eq_ignore_ascii_case(if query.contains('.') {
                    target.host
                } else {
                    target.host.split('.').next().unwrap_or_default()
                })
            {
                return Err(Error::Offline);
            }
            let pin = tunnel::Pin {
                origin: &resolved,
                address,
                expires: SystemTime::now()
                    .checked_add(Budget::OPERATION)
                    .ok_or(Error::Offline)?,
            };
            let peer = pin.validate(&target)?;
            budget
                .stage
                .set(Stage::Tailnet(sinopia_esp32::x4::daily::Outcome::Tunnel));
            let reply = pin.exchange(&mut provider, peer, &target, budget)?;
            budget.stage.set(Stage::Network);
            println!("X4 tunnel response status={}", reply.status);
            Ok(reply)
        })();
        // Always stop the tunnel before releasing the station.
        provider.close().inspect_err(|_| {
            println!("X4 tunnel stop-failed");
            budget.stage.set(Stage::Tailnet(
                sinopia_esp32::x4::daily::Outcome::Disconnect,
            ));
        })?;
        result
    })
}

#[cfg(feature = "x4-tailnet")]
pub(super) fn forget_tailnet() -> bool {
    #[cfg(not(test))]
    {
        idf::forget_tailnet()
    }
    #[cfg(test)]
    {
        native::forget()
    }
}
