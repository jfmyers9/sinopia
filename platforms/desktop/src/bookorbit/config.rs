//! BookOrbit server origin persistence and in-memory session credentials.
//! Only the bare server origin is persisted (`bookorbit.origin`). OPDS and
//! KOReader credentials stay strictly separate and in memory only.

use sinopia::networking::{MAX_URL, Url};
use std::{
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub const OPDS_ROOT: &str = "/api/v1/opds";
pub const ORIGIN_FILE: &str = "bookorbit.origin";
const ORIGIN_HEADER: &str = "Sinopia BookOrbit v1\n";
const MAX_RECORD_BYTES: usize = ORIGIN_HEADER.len() + MAX_URL + 1;

fn invalid_record() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Unrecognized or unsafe BookOrbit settings file.",
    )
}

/// Validate a bare HTTPS origin (`https://host[:port]`) or HTTP loopback IP
/// with an explicit port (`http://127.0.0.1:port` / `http://[::1]:port`),
/// returning its OPDS root URL. Rejects paths, userinfo, queries and fragments.
pub fn opds_endpoint(input: &str) -> Option<Url> {
    if input.len() > MAX_URL || !input.is_ascii() {
        return None;
    }
    let (scheme, authority) = input.strip_suffix('/').unwrap_or(input).split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https")
        && !(scheme.eq_ignore_ascii_case("http")
            && authority
                .parse::<SocketAddr>()
                .is_ok_and(|s| s.ip().is_loopback()))
    {
        return None;
    }
    let mut url = Url::parse(input).ok()?;
    let host = url.host_str()?;
    let port = url.port_or_known_default()?;
    if port == 0
        || !(authority.eq_ignore_ascii_case(host)
            || authority.eq_ignore_ascii_case(&format!("{host}:{port}")))
    {
        return None;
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
        return None;
    }
    url.set_path(OPDS_ROOT);
    (url.as_str().len() <= MAX_URL).then_some(url)
}

/// Validate and normalize a bare origin, preserving explicit ports (such as
/// `http://127.0.0.1:80`) and removing at most one trailing `/`.
pub fn normalize_origin(input: &str) -> Option<String> {
    opds_endpoint(input)?;
    Some(input.strip_suffix('/').unwrap_or(input).to_owned())
}

fn read_origin_file(path: &Path) -> io::Result<Option<String>> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    if !meta.is_file() || meta.len() > MAX_RECORD_BYTES as u64 {
        return Err(invalid_record());
    }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
        return Err(invalid_record());
    }
    let mut file = File::open(path)?;
    let mut bytes = [0; MAX_RECORD_BYTES];
    let record = &mut bytes[..meta.len() as usize];
    file.read_exact(record)?;
    if file.read(&mut [0])? != 0 {
        return Err(invalid_record());
    }
    let text = std::str::from_utf8(record).map_err(|_| invalid_record())?;
    let origin = text
        .strip_prefix(ORIGIN_HEADER)
        .and_then(|s| s.strip_suffix('\n'))
        .ok_or_else(invalid_record)?;
    if normalize_origin(origin).as_deref() != Some(origin) {
        return Err(invalid_record());
    }
    Ok(Some(origin.to_owned()))
}

/// Load a previously remembered BookOrbit origin from `settings_dir`.
pub fn load_origin(settings_dir: &Path) -> io::Result<Option<String>> {
    read_origin_file(&settings_dir.join(ORIGIN_FILE))
}

/// Atomically persist only the validated bare origin in `settings_dir/bookorbit.origin`.
/// Never writes credentials and refuses to overwrite foreign or linked files.
pub fn save_origin(settings_dir: &Path, input: &str) -> io::Result<String> {
    let origin = normalize_origin(input).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Use a bare HTTPS origin or HTTP loopback IP with a port.",
        )
    })?;
    fs::create_dir_all(settings_dir)?;
    let path = settings_dir.join(ORIGIN_FILE);
    let previous = read_origin_file(&path)?;
    if previous.as_deref() == Some(origin.as_str()) {
        return Ok(origin);
    }
    let mut staged = NamedTempFile::new_in(settings_dir)?;
    writeln!(staged, "{ORIGIN_HEADER}{origin}")?;
    staged.as_file().sync_all()?;
    if previous.is_some() {
        if read_origin_file(&path)? != previous {
            return Err(invalid_record());
        }
        staged.persist(path).map_err(|e| e.error)?;
    } else {
        staged.persist_noclobber(path).map_err(|e| e.error)?;
    }
    Ok(origin)
}

/// Remove a previously remembered `bookorbit.origin` record if valid.
pub fn forget_origin(settings_dir: &Path) -> io::Result<()> {
    let path = settings_dir.join(ORIGIN_FILE);
    if read_origin_file(&path)?.is_some() {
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

/// Session-scoped BookOrbit configuration. Credentials live only in memory
/// and are never loaded automatically from ambient shell environment variables.
#[derive(Default)]
pub struct SessionConfig {
    pub origin: Option<String>,
    pub remembered: bool,
    pub opds: Option<(String, String)>,
    pub sync: Option<(String, String)>,
    settings_dir: Option<PathBuf>,
}

impl SessionConfig {
    pub fn load(settings_dir: Option<PathBuf>) -> Self {
        let origin = settings_dir
            .as_deref()
            .and_then(|dir| load_origin(dir).ok().flatten());
        let remembered = origin.is_some();
        Self {
            origin,
            remembered,
            opds: None,
            sync: None,
            settings_dir,
        }
    }

    pub fn settings_dir(&self) -> Option<&Path> {
        self.settings_dir.as_deref()
    }

    pub fn set_server(&mut self, origin: String, remembered: bool) {
        if self.origin.as_deref() != Some(origin.as_str()) {
            self.sign_out_all();
        }
        self.origin = Some(origin);
        self.remembered = remembered;
    }

    pub fn sign_out_opds(&mut self) {
        self.opds = None;
    }

    pub fn sign_out_sync(&mut self) {
        self.sync = None;
    }

    pub fn sign_out_all(&mut self) {
        self.opds = None;
        self.sync = None;
    }

    pub fn clear_server(&mut self) {
        self.sign_out_all();
        self.origin = None;
        self.remembered = false;
    }

    pub fn device_id(&self) -> String {
        device_id(self.settings_dir.as_deref())
    }
}
