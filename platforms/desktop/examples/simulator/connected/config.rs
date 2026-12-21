//! CLI automation is opt-in and bound to its launch origin. A remembered
//! origin is untrusted input and never authorizes reading shell credentials.
use super::{catalog, invalid, preferences};
use sinopia::networking::Cancellation;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{LazyLock, OnceLock},
};

struct Launch {
    origin: String,
    map: Option<PathBuf>,
}

static LAUNCH: OnceLock<Launch> = OnceLock::new();
static CANCEL: LazyLock<Cancellation> = LazyLock::new(Cancellation::default);

pub(super) enum Login {
    SignedOut,
    FromLaunch,
    Session(String, String),
}

impl Login {
    pub fn pair(&self) -> Option<(&str, &str)> {
        match self {
            Login::Session(user, password) => Some((user, password)),
            _ => None,
        }
    }
    pub fn action(&self) -> &'static str {
        match self {
            Login::SignedOut => "Sign in",
            _ => "Change account",
        }
    }
    pub fn status(&self) -> &'static str {
        match self {
            Login::Session(..) => "Signed in",
            Login::FromLaunch => "Launch settings",
            Login::SignedOut => "Not signed in",
        }
    }
}

pub(super) struct Config {
    pub origin: String,
    pub map: Option<PathBuf>,
    pub opds: Login,
    pub sync: Login,
    pub cancel: Cancellation,
    pub remembered: bool,
}

impl Config {
    pub fn new(origin: String, remembered: bool) -> Self {
        Self {
            origin,
            map: None,
            opds: Login::SignedOut,
            sync: Login::SignedOut,
            cancel: CANCEL.clone(),
            remembered,
        }
    }

    pub fn load(root: &Path) -> io::Result<Option<Self>> {
        if let Some(launch) = LAUNCH.get() {
            return Ok(Some(Self {
                map: launch.map.clone(),
                opds: Login::FromLaunch,
                sync: Login::FromLaunch,
                ..Self::new(launch.origin.clone(), false)
            }));
        }
        preferences::load(root)?
            .map(|s| origin(&s).map(|s| Self::new(s, true)))
            .transpose()
    }

    pub fn catalog(&self) -> io::Result<catalog::Browser> {
        if matches!(self.opds, Login::FromLaunch) {
            catalog::Browser::open(&self.origin, &self.cancel)
        } else {
            catalog::Browser::connect(&self.origin, self.opds.pair(), &self.cancel)
        }
    }

    pub fn sign_out(&mut self) {
        self.opds = Login::SignedOut;
        self.sync = Login::SignedOut;
    }
}

pub(super) fn origin(input: &str) -> io::Result<String> {
    super::catalog::endpoint(input).ok_or_else(|| {
        invalid("Use a bare HTTPS BookOrbit origin, or HTTP loopback with a port")
    })?;
    Ok(input.strip_suffix('/').unwrap_or(input).to_owned())
}

pub fn configure(endpoint: Option<String>, map: Option<PathBuf>) -> io::Result<()> {
    if let Some(endpoint) = endpoint {
        LAUNCH
            .set(Launch {
                origin: origin(&endpoint)?,
                map,
            })
            .map_err(|_| invalid("BookOrbit already configured"))?;
    } else if map.is_some() {
        return Err(invalid("--passages requires --bookorbit"));
    }
    Ok(())
}

pub fn cancel() {
    CANCEL.cancel();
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
