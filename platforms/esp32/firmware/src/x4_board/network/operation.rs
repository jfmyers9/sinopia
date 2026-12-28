//! One worker owns a lazy association. The first validated GET pins the
//! route. A BookOrbit review may append history for that document.
//! A separate confirmation uses the original GET, PUT, GET sequence.
use super::*;
use sinopia_kosync::{Sender, Service};
use std::net::Ipv4Addr;
#[cfg(feature = "x4-tailnet")]
use {super::tunnel::Provider, sinopia_esp32::x4::daily::Outcome};

enum Next {
    Check,
    Publish(Service, [u8; 32]),
    Verify(Service, [u8; 32]),
    History([u8; 32]),
    Done,
}

pub(crate) struct Operation<'a> {
    station: &'a mut dyn Station,
    started: bool,
    ssid: &'a str,
    password: &'a str,
    origin: &'a str,
    budget: &'a Budget<'a>,
    address: Option<Ipv4Addr>,
    #[cfg(feature = "x4-tailnet")]
    native: Option<native::Native<'a>>,
    #[cfg(feature = "x4-tailnet")]
    pub(crate) resolved: String,
    expires: SystemTime,
    next: Next,
}

// Keep the exclusive station lock until the final cleanup, even when the
// protocol aborts locally between requests. No radio work until send().
pub(crate) fn with_operation<T>(
    ssid: &str,
    password: &str,
    origin: &str,
    budget: &Budget<'_>,
    #[cfg(feature = "x4-tailnet")] login: Option<&dyn Fn(&str)>,
    work: impl FnOnce(&mut Operation<'_>) -> T,
) -> Result<T> {
    backend::exclusive(|station| {
        let mut op = Operation {
            station,
            ssid,
            password,
            origin,
            budget,
            started: false,
            address: None,
            expires: UNIX_EPOCH,
            next: Next::Check,
            #[cfg(feature = "x4-tailnet")]
            native: login.map(|login| native::Native::new(budget, login)),
            #[cfg(feature = "x4-tailnet")]
            resolved: String::new(),
        };
        let output = work(&mut op);
        op.close()?;
        Ok(output)
    })
}

impl Sender for Operation<'_> {
    fn send(&mut self, request: Request) -> Result<Response> {
        // Consume the step before parsing or doing I/O. No replay after
        // cancellation, a failed TLS shutdown or an ambiguous response.
        let step = std::mem::replace(&mut self.next, Next::Done);
        if matches!(step, Next::Check) {
            // SD revalidation can be lengthy. Charge only network work to
            // this budget; later exchanges must not renew it.
            self.budget.deadline.set(Instant::now() + Budget::OPERATION);
        }
        if request.method == "POST" {
            let (Next::Publish(Service::BookOrbit, doc) | Next::History(doc)) = step else {
                return Err(Error::Offline);
            };
            self.budget.check()?;
            let document = sinopia_kosync::page_stats_request(&request)
                .filter(|id| id.as_bytes() == doc)
                .ok_or(Error::Offline)?;
            let response = self.exchange(Payload::Progress(Progress {
                method: "POST",
                service: Service::BookOrbit,
                path: "/api/v1/koreader/plugin/page-stats",
                accept: "application/json",
                document,
                user: &request.headers[1].1,
                key: &request.headers[2].1,
                put: Some(&request.body),
            }))?;
            if matches!(response.status, 200 | 201) {
                self.next = Next::History(doc);
            }
            return Ok(response);
        }
        let progress = preflight(&request, self.budget)?;
        let next = match (step, progress.put.is_some()) {
            (Next::Check, false) => Next::Publish(
                progress.service,
                progress
                    .document
                    .as_bytes()
                    .try_into()
                    .map_err(|_| Error::Offline)?,
            ),
            (Next::Publish(service, doc), true)
                if service == progress.service && doc == progress.document.as_bytes() =>
            {
                Next::Verify(service, doc)
            }
            (Next::Verify(service, doc), false)
                if service == progress.service && doc == progress.document.as_bytes() =>
            {
                Next::Done
            }
            _ => return Err(Error::Offline),
        };
        let response = self.exchange(Payload::Progress(progress))?;
        if response.status == 200 {
            self.next = next;
        }
        Ok(response)
    }
}

impl Operation<'_> {
    #[cfg(feature = "x4-tailnet")]
    pub(super) fn sign_in(&mut self) -> Result<()> {
        self.associate()?;
        // An empty selector never admits a peer from a map. This operation
        // ends at ML_STATE_CONNECTED, before DNS, peer lookup or HTTPS.
        self.native.as_mut().ok_or(Error::Offline)?.sign_in("")
    }

    pub(super) fn single(&mut self, request: Request) -> Result<Response> {
        self.exchange(Payload::Progress(preflight(&request, self.budget)?))
    }

    fn associate(&mut self) -> Result<()> {
        let budget = self.budget;
        budget.check()?;
        if !self.started {
            validate_wifi(self.ssid, self.password, budget)?;
            self.started = true;
            self.station.start(self.ssid, self.password, budget)?;
            println!("X4 sync station-ready");
            clock(budget)?;
            println!("X4 sync clock-ready");
            self.expires = SystemTime::now()
                .checked_add(Budget::OPERATION)
                .ok_or(Error::Offline)?;
        }
        let now = SystemTime::now();
        if !valid_clock(now) || now >= self.expires {
            return Err(Error::Offline);
        }
        Ok(())
    }

    pub(super) fn catalog(&mut self, request: catalog::Get<'_>) -> Result<()> {
        self.exchange(Payload::Catalog(request)).map(|_| ())
    }

    fn exchange(&mut self, request: Payload<'_>) -> Result<Response> {
        #[cfg(feature = "x4-tailnet")]
        if self.native.is_some() {
            return self.tunnel(request);
        }
        // A private lookup failure returns from tunnel above. Never give
        // short names or the reserved tailnet suffix to station DNS.
        let mut target = request.target(self.origin)?;
        if !target.host.contains('.') || tailnet_host(target.host) {
            return Err(Error::Offline);
        }
        self.associate()?;
        let address = match self.address {
            Some(ip) => ip,
            None => {
                let ip = backend::address(target.host, self.budget)?;
                self.address = Some(ip);
                ip
            }
        };
        self.budget.check()?;
        println!("X4 sync tls-start");
        let result = backend::send(&mut target, address, self.budget);
        self.budget.check()?;
        result
    }

    #[cfg(feature = "x4-tailnet")]
    fn tunnel(&mut self, request: Payload<'_>) -> Result<Response> {
        let (authority, query, port) =
            sinopia_esp32::x4::connect::parse_tailnet(self.origin).ok_or(Error::Offline)?;
        self.associate()?;
        let budget = self.budget;
        let provider = self.native.as_mut().ok_or(Error::Offline)?;
        let mut buf = [0u8; 254];
        let name = if let Some(address) = self.address {
            let (current, name) = provider.lookup(&mut buf)?;
            if current != address {
                return Err(Error::Offline);
            }
            name
        } else {
            let (address, name) = provider.resolve(query, &mut buf)?;
            self.resolved
                .try_reserve_exact(268)
                .map_err(|_| Error::TooLarge)?;
            self.resolved.push_str("https://");
            self.resolved.push_str(name);
            self.resolved.push_str(&authority[query.len()..]);
            self.address = Some(address);
            // Approval can take longer than the TLS window. Start the pin
            // once, after enrollment, and never extend it on reconnect.
            self.expires = SystemTime::now()
                .checked_add(Budget::OPERATION)
                .ok_or(Error::Offline)?;
            name
        };
        let mut target = request.target(&self.resolved)?;
        if target.host != name
            || target.port != port
            || !query.eq_ignore_ascii_case(if query.contains('.') {
                name
            } else {
                name.split('.').next().unwrap_or_default()
            })
        {
            return Err(Error::Offline);
        }
        let pin = tunnel::Pin {
            origin: &self.resolved,
            address: self.address.ok_or(Error::Offline)?,
            expires: self.expires,
        };
        let peer = pin.validate(&target)?;
        budget.stage.set(Stage::Tailnet(Outcome::Tunnel));
        println!("X4 sync tls-start");
        let result = pin.exchange(provider, peer, &mut target, budget);
        provider.disconnect()?;
        println!("X4 sync tls-released");
        budget.check()?;
        let reply = result?;
        budget.stage.set(Stage::Network);
        println!("X4 tunnel response status={}", reply.status);
        Ok(reply)
    }

    fn close(&mut self) -> Result<()> {
        if !std::mem::take(&mut self.started) {
            return Ok(());
        }
        #[cfg(feature = "x4-tailnet")]
        let tunnel = self
            .native
            .as_mut()
            .map_or(Ok(()), |provider| provider.close())
            .inspect_err(|_| {
                println!("X4 tunnel stop-failed");
                self.budget.stage.set(Stage::Tailnet(Outcome::Disconnect));
            });
        let station = self.station.close();
        if station.is_ok() {
            println!("X4 sync station-released");
        } else {
            println!("X4 sync station-stop-failed");
        }
        #[cfg(feature = "x4-tailnet")]
        tunnel?;
        station?;
        self.budget.check()
    }
}

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
