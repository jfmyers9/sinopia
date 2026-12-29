//! Explicit local storage only. No USB-visible files, KOReader credentials or logs.
use super::*;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

const NAME: &str = "bookorbit";

fn private_directory(dir: &Path) -> io::Result<()> {
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(())
}

pub(super) fn load(dir: &Path) -> Option<[String; 5]> {
    private_directory(dir).ok()?;
    let path = dir.join(NAME);
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut data = String::new();
    File::open(path)
        .ok()?
        .take(1024)
        .read_to_string(&mut data)
        .ok()?;
    let mut lines = data.split('\n');
    let mut fields: [String; 5] = Default::default();
    for field in &mut fields {
        let value = lines.next()?;
        if value.len() > 192 || value.chars().any(char::is_control) {
            return None;
        }
        *field = value.into();
    }
    lines.next().is_none().then_some(fields)
}

pub(super) fn save(dir: &Path, fields: &[String; 5]) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    let mut options = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        builder.mode(0o700);
        options.mode(0o600);
    }
    if !dir.try_exists()? {
        builder.create(dir)?;
    }
    private_directory(dir)?;
    let tmp = dir.join("bookorbit.new");
    // A single launcher owns this private directory. Remove only the
    // uncommitted name and still create exclusively without following links.
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        other => other?,
    }
    let mut f = options.write(true).create_new(true).open(&tmp)?;
    let result = (|| {
        f.write_all(fields.join("\n").as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, dir.join(NAME))
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub(super) fn forget(dir: &Path) -> io::Result<()> {
    if !dir.try_exists()? {
        return Ok(());
    }
    private_directory(dir)?;
    for name in [NAME, "bookorbit.new"] {
        match fs::remove_file(dir.join(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            other => other?,
        }
    }
    Ok(())
}
