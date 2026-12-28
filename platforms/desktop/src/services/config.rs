//! Independent OPDS catalog and KOReader Sync preferences.
//!
//! Settings contain validated endpoints and optionally an opaque Keychain slot.
//! - `opds.url`: `Sinopia OPDS v1\n<url>\n`
//! - `koreader-sync.conf`: `Sinopia KOReader Sync v1\n<kosync|bookorbit>\n<origin>\n`
//!
//! Legacy `bookorbit.origin` files remain readable as a fallback when the
//! dedicated file for a service is absent. OPDS credentials are session-only.
//! Saving a KOReader login on macOS requires a separate explicit choice.

mod account;

use sinopia::networking::{MAX_URL, Url};
use sinopia_kosync::Service;
use std::{
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub const OPDS_FILE: &str = "opds.url";
pub const SYNC_FILE: &str = "koreader-sync.conf";
pub const LEGACY_BOOKORBIT_FILE: &str = "bookorbit.origin";
pub use sinopia_reader::opds::catalog::ROOT as BOOKORBIT_OPDS_PATH;

const OPDS_HEADER: &str = "Sinopia OPDS v1\n";
const SYNC_HEADER: &str = "Sinopia KOReader Sync v1\n";
const LEGACY_BOOKORBIT_HEADER: &str = "Sinopia BookOrbit v1\n";

const MAX_OPDS_RECORD_BYTES: usize = OPDS_HEADER.len() + MAX_URL + 1;
const MAX_SYNC_RECORD_BYTES: usize = SYNC_HEADER.len() + "bookorbit\n".len() + MAX_URL + 1;
const MAX_LEGACY_RECORD_BYTES: usize = LEGACY_BOOKORBIT_HEADER.len() + MAX_URL + 1;

fn invalid_record() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Unrecognized or unsafe service settings file.",
    )
}

/// Human-readable name for the selected KOReader Sync protocol mode.
pub fn mode_label(service: Service) -> &'static str {
    match service {
        Service::KoSync => "Standard KOSync",
        Service::BookOrbit => "BookOrbit",
    }
}

/// Toggle between Standard KOSync and BookOrbit protocol modes.
pub fn other_service(service: Service) -> Service {
    match service {
        Service::KoSync => Service::BookOrbit,
        Service::BookOrbit => Service::KoSync,
    }
}

fn serialize_mode(service: Service) -> &'static str {
    match service {
        Service::KoSync => "kosync",
        Service::BookOrbit => "bookorbit",
    }
}

fn parse_mode(raw: &str) -> Option<Service> {
    match raw {
        "kosync" => Some(Service::KoSync),
        "bookorbit" => Some(Service::BookOrbit),
        _ => None,
    }
}

fn validate_authority(scheme: &str, authority: &str, url: &Url) -> bool {
    if authority.is_empty()
        || authority.contains(['/', '\\', '?', '#', '@', '%'])
        || authority.ends_with(':')
    {
        return false;
    }
    let allowed_scheme = scheme.eq_ignore_ascii_case("https")
        || (scheme.eq_ignore_ascii_case("http")
            && authority
                .parse::<SocketAddr>()
                .is_ok_and(|s| s.ip().is_loopback() && s.port() != 0));
    if !allowed_scheme
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.as_str().len() > MAX_URL
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let Some(port) = url.port_or_known_default() else {
        return false;
    };
    if port == 0
        || !(authority.eq_ignore_ascii_case(host)
            || authority.eq_ignore_ascii_case(&format!("{host}:{port}")))
    {
        return false;
    }
    if let Some(domain) = url.domain()
        && (domain.len() > 253
            || domain.split('.').any(|label| {
                !(1..=63).contains(&label.len())
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }))
    {
        return false;
    }
    true
}

/// Validate any full HTTPS OPDS feed URL (`https://host[:port]/...`) or HTTP
/// loopback IP with an explicit port (`http://127.0.0.1:port/...` /
/// `http://[::1]:port/...`). Rejects userinfo, fragments, non-ASCII, control or
/// whitespace bytes, >`MAX_URL`, and non-loopback plain HTTP.
pub fn opds_url(input: &str) -> Option<Url> {
    if input.is_empty()
        || input.len() > MAX_URL
        || !input.is_ascii()
        || input.contains('#')
        || input
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return None;
    }
    let (scheme, rest) = input.split_once("://")?;
    let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let url = Url::parse(input).ok()?;
    validate_authority(scheme, authority, &url).then_some(url)
}

/// Validate an OPDS feed URL, preserving explicit ports and exact feed paths.
pub fn normalize_opds_url(input: &str) -> Option<String> {
    opds_url(input)?;
    Some(input.to_owned())
}

/// Validate and normalize a bare HTTPS origin (`https://host[:port]`) or HTTP
/// loopback IP with an explicit port (`http://127.0.0.1:port` /
/// `http://[::1]:port`), removing at most one trailing `/`. Rejects paths,
/// userinfo, queries and fragments.
pub fn normalize_origin(input: &str) -> Option<String> {
    if input.is_empty()
        || input.len() > MAX_URL
        || !input.is_ascii()
        || input
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return None;
    }
    let trimmed = input.strip_suffix('/').unwrap_or(input);
    let (scheme, authority) = trimmed.split_once("://")?;
    let url = Url::parse(trimmed).ok()?;
    validate_authority(scheme, authority, &url).then(|| trimmed.to_owned())
}

/// Derive a BookOrbit OPDS feed URL (`<origin>/api/v1/opds`) from a validated
/// bare server origin.
pub fn bookorbit_opds_url(origin: &str) -> Option<String> {
    let origin = normalize_origin(origin)?;
    let full = format!("{origin}{BOOKORBIT_OPDS_PATH}");
    normalize_opds_url(&full)
}

/// Persisted KOReader Sync server origin and protocol mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncEndpoint {
    pub origin: String,
    pub service: Service,
}

fn read_bounded_file(path: &Path, max_bytes: usize) -> io::Result<Option<String>> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    if !meta.is_file() || meta.len() > max_bytes as u64 {
        return Err(invalid_record());
    }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
        return Err(invalid_record());
    }
    let mut file = File::open(path)?;
    let mut bytes = vec![0; meta.len() as usize];
    file.read_exact(&mut bytes)?;
    if file.read(&mut [0])? != 0 {
        return Err(invalid_record());
    }
    let text = String::from_utf8(bytes).map_err(|_| invalid_record())?;
    Ok(Some(text))
}

fn read_opds_file(path: &Path) -> io::Result<Option<String>> {
    let Some(text) = read_bounded_file(path, MAX_OPDS_RECORD_BYTES)? else {
        return Ok(None);
    };
    let url = text
        .strip_prefix(OPDS_HEADER)
        .and_then(|s| s.strip_suffix('\n'))
        .ok_or_else(invalid_record)?;
    if normalize_opds_url(url).as_deref() != Some(url) {
        return Err(invalid_record());
    }
    Ok(Some(url.to_owned()))
}

fn read_sync_file(path: &Path) -> io::Result<Option<SyncEndpoint>> {
    let Some(text) = read_bounded_file(path, MAX_SYNC_RECORD_BYTES)? else {
        return Ok(None);
    };
    let body = text
        .strip_prefix(SYNC_HEADER)
        .and_then(|s| s.strip_suffix('\n'))
        .ok_or_else(invalid_record)?;
    let (mode_raw, origin) = body.split_once('\n').ok_or_else(invalid_record)?;
    let service = parse_mode(mode_raw).ok_or_else(invalid_record)?;
    if normalize_origin(origin).as_deref() != Some(origin) {
        return Err(invalid_record());
    }
    Ok(Some(SyncEndpoint {
        origin: origin.to_owned(),
        service,
    }))
}

fn read_legacy_origin_file(path: &Path) -> io::Result<Option<String>> {
    let Some(text) = read_bounded_file(path, MAX_LEGACY_RECORD_BYTES)? else {
        return Ok(None);
    };
    let origin = text
        .strip_prefix(LEGACY_BOOKORBIT_HEADER)
        .and_then(|s| s.strip_suffix('\n'))
        .ok_or_else(invalid_record)?;
    if normalize_origin(origin).as_deref() != Some(origin) {
        return Err(invalid_record());
    }
    Ok(Some(origin.to_owned()))
}

fn write_atomic_record<T: PartialEq>(
    settings_dir: &Path,
    filename: &str,
    expected: &T,
    content: &str,
    read_existing: impl Fn(&Path) -> io::Result<Option<T>>,
) -> io::Result<()> {
    fs::create_dir_all(settings_dir)?;
    let path = settings_dir.join(filename);
    let previous = read_existing(&path)?;
    if previous.as_ref() == Some(expected) {
        return Ok(());
    }
    let mut staged = NamedTempFile::new_in(settings_dir)?;
    staged.write_all(content.as_bytes())?;
    staged.as_file().sync_all()?;
    if previous.is_some() {
        if read_existing(&path)? != previous {
            return Err(invalid_record());
        }
        staged.persist(path).map_err(|e| e.error)?;
    } else {
        staged.persist_noclobber(path).map_err(|e| e.error)?;
    }
    Ok(())
}

/// Load a remembered OPDS feed URL from `settings_dir/opds.url`.
pub fn load_opds_url(settings_dir: &Path) -> io::Result<Option<String>> {
    read_opds_file(&settings_dir.join(OPDS_FILE))
}

/// Atomically persist a validated OPDS feed URL in `settings_dir/opds.url`.
/// Never writes credentials and refuses to overwrite foreign or linked files.
pub fn save_opds_url(settings_dir: &Path, input: &str) -> io::Result<String> {
    let url = normalize_opds_url(input).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Use an HTTPS OPDS feed URL or HTTP loopback IP with a port.",
        )
    })?;
    let content = format!("{OPDS_HEADER}{url}\n");
    write_atomic_record(settings_dir, OPDS_FILE, &url, &content, read_opds_file)?;
    Ok(url)
}

/// Remove a previously remembered `opds.url` record if valid.
pub fn forget_opds_url(settings_dir: &Path) -> io::Result<()> {
    let path = settings_dir.join(OPDS_FILE);
    if read_opds_file(&path)?.is_some() {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Load a remembered KOReader Sync endpoint from `settings_dir/koreader-sync.conf`.
pub fn load_sync_config(settings_dir: &Path) -> io::Result<Option<SyncEndpoint>> {
    read_sync_file(&settings_dir.join(SYNC_FILE))
}

/// Atomically persist a validated KOReader Sync server and protocol mode in
/// `settings_dir/koreader-sync.conf`. Never writes credentials.
pub fn save_sync_config(
    settings_dir: &Path,
    input: &str,
    service: Service,
) -> io::Result<SyncEndpoint> {
    let origin = normalize_origin(input).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Use a bare HTTPS origin or HTTP loopback IP with a port.",
        )
    })?;
    let endpoint = SyncEndpoint { origin, service };
    let mode = serialize_mode(service);
    let content = format!("{SYNC_HEADER}{mode}\n{}\n", endpoint.origin);
    write_atomic_record(settings_dir, SYNC_FILE, &endpoint, &content, read_sync_file)?;
    Ok(endpoint)
}

/// Remove a previously remembered `koreader-sync.conf` record if valid.
pub fn forget_sync_config(settings_dir: &Path) -> io::Result<()> {
    let path = settings_dir.join(SYNC_FILE);
    if read_sync_file(&path)?.is_some() {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Load a legacy `bookorbit.origin` record if present and valid.
pub fn load_legacy_bookorbit_origin(settings_dir: &Path) -> io::Result<Option<String>> {
    read_legacy_origin_file(&settings_dir.join(LEGACY_BOOKORBIT_FILE))
}

/// Remove a legacy `bookorbit.origin` record if valid.
pub fn forget_legacy_bookorbit_origin(settings_dir: &Path) -> io::Result<()> {
    let path = settings_dir.join(LEGACY_BOOKORBIT_FILE);
    if read_legacy_origin_file(&path)?.is_some() {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Deterministic, non-identifying device label derived from the settings path.
/// Never sends local directory paths over the network.
pub fn device_id(settings_dir: Option<&Path>) -> String {
    let mut hasher = DefaultHasher::new();
    "sinopia-desktop-v1".hash(&mut hasher);
    if let Some(dir) = settings_dir {
        dir.canonicalize()
            .as_deref()
            .unwrap_or(dir)
            .hash(&mut hasher);
    }
    format!("sinopia-{:016x}", hasher.finish())
}

/// Session-scoped configuration for independent OPDS Catalog and KOReader Sync
/// services. The window never reads credentials from shell variables.
pub struct SessionConfig {
    pub opds_url: Option<String>,
    pub opds_remembered: bool,
    pub opds_from_legacy: bool,
    pub opds_auth: Option<(String, String)>,

    pub sync_origin: Option<String>,
    pub sync_service: Service,
    pub sync_remembered: bool,
    pub sync_from_legacy: bool,
    pub sync_auth: Option<(String, String)>,

    settings_dir: Option<PathBuf>,
    account: account::Account,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            opds_url: None,
            opds_remembered: false,
            opds_from_legacy: false,
            opds_auth: None,
            sync_origin: None,
            sync_service: Service::KoSync,
            sync_remembered: false,
            sync_from_legacy: false,
            sync_auth: None,
            settings_dir: None,
            account: account::Account::default(),
        }
    }
}

impl SessionConfig {
    pub fn load(settings_dir: Option<PathBuf>) -> Self {
        let mut config = Self {
            settings_dir: settings_dir.clone(),
            ..Self::default()
        };
        let Some(dir) = settings_dir.as_deref() else {
            return config;
        };
        let legacy = load_legacy_bookorbit_origin(dir).ok().flatten();

        match load_opds_url(dir) {
            Ok(Some(url)) => {
                config.opds_url = Some(url);
                config.opds_remembered = true;
            }
            Ok(None) => {
                if let Some(origin) = legacy.as_deref()
                    && let Some(url) = bookorbit_opds_url(origin)
                {
                    config.opds_url = Some(url);
                    config.opds_remembered = true;
                    config.opds_from_legacy = true;
                }
            }
            Err(_) => {}
        }

        match load_sync_config(dir) {
            Ok(Some(endpoint)) => {
                config.sync_origin = Some(endpoint.origin);
                config.sync_service = endpoint.service;
                config.sync_remembered = true;
                config.load_login(dir);
            }
            Ok(None) => {
                if let Some(origin) = legacy {
                    config.sync_origin = Some(origin);
                    config.sync_service = Service::BookOrbit;
                    config.sync_remembered = true;
                    config.sync_from_legacy = true;
                }
            }
            Err(_) => {}
        }

        config
    }

    pub fn settings_dir(&self) -> Option<&Path> {
        self.settings_dir.as_deref()
    }

    pub fn set_opds(&mut self, url: String, remembered: bool) {
        if self.opds_url.as_deref() != Some(url.as_str()) {
            self.opds_auth = None;
        }
        self.opds_url = Some(url);
        self.opds_remembered = remembered;
        self.opds_from_legacy = false;
    }

    pub fn clear_opds(&mut self) {
        self.opds_auth = None;
        self.opds_url = None;
        self.opds_remembered = false;
        self.opds_from_legacy = false;
    }

    pub fn sign_out_opds(&mut self) {
        self.opds_auth = None;
    }

    pub fn set_sync(&mut self, origin: String, service: Service, remembered: bool) {
        if self.sync_origin.as_deref() != Some(origin.as_str()) || self.sync_service != service {
            self.sign_out_sync();
        } else if self.sync_remembered && !remembered {
            let _ = self.forget_login();
        }
        self.sync_origin = Some(origin);
        self.sync_service = service;
        self.sync_remembered = remembered;
        self.sync_from_legacy = false;
    }

    pub fn set_sync_service(&mut self, service: Service) {
        if self.sync_service != service {
            self.sign_out_sync();
            self.sync_service = service;
        }
    }

    pub fn clear_sync(&mut self) {
        self.sign_out_sync();
        self.sync_origin = None;
        self.sync_service = Service::KoSync;
        self.sync_remembered = false;
        self.sync_from_legacy = false;
    }

    pub fn sign_out_sync(&mut self) {
        let _ = self.forget_login();
        self.sync_auth = None;
    }

    /// Populate both OPDS (`<origin>/api/v1/opds`) and KOReader Sync
    /// (`<origin>`, `Service::BookOrbit`) in one step while keeping them
    /// independently editable afterward.
    pub fn apply_bookorbit_preset(&mut self, origin: String, remembered: bool) {
        if let Some(opds) = bookorbit_opds_url(&origin) {
            self.set_opds(opds, remembered);
        }
        self.set_sync(origin, Service::BookOrbit, remembered);
    }

    pub fn device_id(&self) -> String {
        device_id(self.settings_dir.as_deref())
    }
}
