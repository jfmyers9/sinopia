//! One BookOrbit endpoint per simulator process. No accounts on disk.
use super::invalid;
use sinopia::networking::Cancellation;
use std::{io, path::PathBuf, sync::OnceLock};

pub(super) struct Config {
    pub origin: String,
    pub map: Option<PathBuf>,
    pub cancel: Cancellation,
}

pub(super) static SERVICE: OnceLock<Config> = OnceLock::new();

fn origin(input: &str) -> io::Result<String> {
    super::catalog::endpoint(input).ok_or_else(|| {
        invalid("Use a bare HTTPS BookOrbit origin, or HTTP loopback with a port")
    })?;
    Ok(input.strip_suffix('/').unwrap_or(input).to_owned())
}

pub fn configure(endpoint: Option<String>, map: Option<PathBuf>) -> io::Result<()> {
    if let Some(endpoint) = endpoint {
        SERVICE
            .set(Config {
                origin: origin(&endpoint)?,
                map,
                cancel: Cancellation::default(),
            })
            .map_err(|_| invalid("BookOrbit already configured"))?;
    } else if map.is_some() {
        return Err(invalid("--passages requires --bookorbit"));
    }
    Ok(())
}

pub fn cancel() {
    if let Some(config) = SERVICE.get() {
        config.cancel.cancel();
    }
}

#[test]
fn reject_ambiguous_origins_before_creating_a_card() {
    for bad in [
        "http://localhost:80",
        "http://127.0.0.1",
        "http://192.0.2.1:8080",
        "https://user:pass@example.org",
        "https://example.org?key",
        "https://example.org/..",
        "https://example.org:0",
        "https://example.org//",
    ] {
        assert!(origin(bad).is_err());
    }
    assert_eq!(
        origin("https://example.org/").unwrap(),
        "https://example.org"
    );
    assert!(origin("http://127.0.0.1:80").is_ok());
}
