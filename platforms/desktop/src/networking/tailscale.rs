//! Host networking supplies MagicDNS and the VPN route. Keep the HTTPS
//! hostname intact for rustls and restrict the socket addresses inside ureq.

use std::net::IpAddr;

use ureq::unversioned::{
    resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
    transport::{Connector, DefaultConnector, NextTimeout},
};

use super::{Agent, Client, Config, Error, TlsConfig, Url, check_url, http::Uri};

#[cfg(test)]
mod tests;

impl Client {
    /// Restrict every exchange, including OPDS acquisitions and redirect
    /// hops, to this one machine.tailnet.ts.net HTTPS origin. Callers taking
    /// raw input must reject userinfo and non-ASCII authorities before URL
    /// parsing, which can normalize them away.
    pub fn tailscale(endpoint: &Url) -> Result<Self, Error> {
        Self::tailnet_client(
            endpoint,
            DefaultResolver::default(),
            DefaultConnector::default(),
        )
    }

    fn tailnet_client(
        endpoint: &Url,
        resolver: impl Resolver,
        connector: impl Connector,
    ) -> Result<Self, Error> {
        check_url(endpoint)?;
        let (machine, tailnet) = endpoint
            .domain()
            .and_then(|name| name.strip_suffix(".ts.net"))
            .and_then(|prefix| prefix.split_once('.'))
            .ok_or(Error::InvalidUrl)?;
        if endpoint.scheme() != "https"
            || endpoint.port() == Some(0)
            || !dns_label(machine)
            || !dns_label(tailnet)
        {
            return Err(Error::InvalidUrl);
        }
        let config = Self::config(TlsConfig::default());
        Ok(Self {
            agent: Agent::with_parts(config, connector, TailnetResolver(resolver)),
            pinned_origin: Some(endpoint.origin()),
        })
    }
}

fn dns_label(label: &str) -> bool {
    (1..=63).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && !label.starts_with("xn--")
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[derive(Debug)]
struct TailnetResolver<R>(R);

impl<R: Resolver> Resolver for TailnetResolver<R> {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        // The direct TCP connector consumes this exact bounded list. Reject
        // mixed answers so even a later connection attempt stays on-tailnet.
        let addresses = self.0.resolve(uri, config, timeout)?;
        let port = uri.port_u16().unwrap_or(443);
        if addresses.is_empty()
            || addresses
                .iter()
                .any(|addr| addr.port() != port || !tailnet_ip(addr.ip()))
        {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(addresses)
    }
}

fn tailnet_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => matches!(v4.octets(), [100, 64..=127, _, _]),
        IpAddr::V6(v6) => v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}
