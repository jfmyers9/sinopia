use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub fn directory() -> Option<PathBuf> {
    let configured = |name| {
        env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(path) =
        configured("SINOPIA_PROGRESS_DIR").or_else(|| configured("RUSTLE_PROGRESS_DIR"))
    {
        return Some(path);
    }
    if let Some(root) = configured("XDG_STATE_HOME").filter(|p| p.is_absolute()) {
        return Some(root.join("sinopia"));
    }
    Some(env::home_dir()?.join(if cfg!(target_os = "macos") {
        "Library/Application Support/Sinopia"
    } else {
        ".local/state/sinopia"
    }))
}

pub fn stamp(path: &Path) -> Option<String> {
    let file = fs::metadata(path).ok()?;
    let time = file
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    #[cfg(unix)]
    let key = {
        use std::os::unix::fs::MetadataExt;
        format!("{}-{}", file.dev(), file.ino())
    };
    #[cfg(not(unix))]
    let key = String::new();
    Some(format!("{key}-{}-{time}", file.len()))
}

pub fn save_records<'a>(
    dir: &Path,
    name: &str,
    records: impl IntoIterator<Item = (&'a String, &'a String)>,
) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join(name);
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&temp)?;
    let result = records
        .into_iter()
        .try_for_each(|(id, hint)| writeln!(file, "{id} {hint}"));
    drop(file);
    let result = result.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
