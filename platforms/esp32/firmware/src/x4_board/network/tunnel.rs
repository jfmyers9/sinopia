//! One HTTPS exchange through a single pinned tailnet peer. The
//! provider owns the tunnel, TCP and TLS. No system resolver or TCP dialer
//! belongs here, even if direct and relay setup both fail.
use super::{Budget, Error, Response, Result, SystemTime, Target, http, tailnet_host, valid_clock};
#[cfg(test)]
use super::{Request, backend, preflight};
use std::net::{Ipv4Addr, SocketAddrV4};

/// Supplied independently of the HTTP request, from the authenticated map.
/// The hostname, port and address must all refer to the same peer.
pub(super) struct Pin<'a> {
    pub origin: &'a str,
    pub address: Ipv4Addr,
    pub expires: SystemTime,
}

/// A provider (e.g. MicroLink plus TLS over its TCP stream) must dial only
/// this address inside the tunnel. Use server_name for SNI and certificate
/// verification. Never pass the name to a LAN resolver. Poll the shared
/// budget during setup and use bounded, cancellable stream operations.
pub(super) trait Provider: http::Stream {
    fn connect(&mut self, peer: SocketAddrV4, server_name: &str, budget: &Budget<'_>)
    -> Result<()>;

    /// Report only a live, authorized tunnel with verified TLS. Return None
    /// on key expiry, loss of the route or failed certificate verification.
    fn verified_peer(&self) -> Option<(SocketAddrV4, &str)>;

    /// Release TLS, stream and tunnel, including after partial setup.
    fn close(&mut self) -> Result<()>;
}

struct Pinned<'a, P> {
    provider: &'a mut P,
    peer: SocketAddrV4,
    name: &'a str,
    expires: SystemTime,
}

impl<P: Provider> Pinned<'_, P> {
    fn check(&self) -> Result<()> {
        let now = SystemTime::now();
        if !valid_clock(now)
            || now >= self.expires
            || self.provider.verified_peer() != Some((self.peer, self.name))
        {
            return Err(Error::Offline);
        }
        Ok(())
    }
}

impl<P: Provider> http::Stream for Pinned<'_, P> {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        self.check()?;
        self.provider.write(bytes)
    }

    fn read(&mut self, bytes: &mut [u8]) -> Result<usize> {
        self.check()?;
        self.provider.read(bytes)
    }
}

impl Pin<'_> {
    pub(super) fn validate(&self, target: &Target<'_, '_>) -> Result<SocketAddrV4> {
        let (_, host, port) =
            sinopia_esp32::x4::connect::parse_origin(self.origin).ok_or(Error::Offline)?;
        // parse_origin already enforces ASCII DNS label syntax and bounds.
        if !host.eq_ignore_ascii_case(target.host)
            || port != target.port
            || !tailnet_host(host)
            || host.split('.').count() != 4
            || host.split('.').take(2).any(|label| {
                label
                    .get(..4)
                    .is_some_and(|s| s.eq_ignore_ascii_case("xn--"))
            })
            || !matches!(self.address.octets(), [100, 64..=127, _, _])
            || SystemTime::now() >= self.expires
        {
            return Err(Error::Offline);
        }
        Ok(SocketAddrV4::new(self.address, port))
    }

    pub(super) fn exchange(
        &self,
        provider: &mut impl Provider,
        peer: SocketAddrV4,
        target: &mut Target<'_, '_>,
        budget: &Budget<'_>,
    ) -> Result<Response> {
        if SystemTime::now() >= self.expires {
            return Err(Error::Offline);
        }

        provider.connect(peer, target.host, budget)?;
        budget.check()?;
        let mut stream = Pinned {
            provider,
            peer,
            name: target.host,
            expires: self.expires,
        };
        let response = http::exchange(&mut stream, target, budget)?;
        stream.check()?;
        Ok(response)
    }

    #[cfg(test)]
    pub(super) fn fetch(
        &self,
        provider: &mut impl Provider,
        ssid: &str,
        password: &str,
        origin: &str,
        request: Request,
        budget: &Budget<'_>,
    ) -> Result<Response> {
        let mut target = super::Payload::Progress(preflight(&request, budget)?).target(origin)?;
        let peer = self.validate(&target)?;
        backend::run(ssid, password, budget, || {
            super::clock(budget)?;
            let result = self.exchange(provider, peer, &mut target, budget);
            // Always finish the tunnel before the station. Never return a
            // response if cleanup failed or cancellation raced the final read.
            provider.close()?;
            result
        })
    }
}
