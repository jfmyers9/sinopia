//! One server per marked, single-writer simulator card. This record has no
//! account fields, credential source, service path or connection policy.
use super::catalog::endpoint;
use sinopia::networking::MAX_URL;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const FILE: &str = "bookorbit.origin";
const HEADER: &str = "Sinopia BookOrbit v1\n";
const CAPACITY: usize = HEADER.len() + MAX_URL + 1;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Unrecognized or unsafe BookOrbit settings. Check the simulator card.",
    )
}

// Keep explicit default ports: http://127.0.0.1:80 is valid, but URL
// serialization would drop the port and make the result invalid on restart.
fn bare(input: &str) -> Option<&str> {
    endpoint(input)?;
    Some(input.strip_suffix('/').unwrap_or(input))
}

fn read_file(path: &Path) -> io::Result<Option<String>> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    if !meta.is_file() || meta.len() > CAPACITY as u64 {
        return Err(invalid());
    }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
        return Err(invalid());
    }
    let mut file = File::open(path)?;
    let mut bytes = [0; CAPACITY];
    let record = &mut bytes[..meta.len() as usize];
    file.read_exact(record)?;
    if file.read(&mut [0])? != 0 {
        return Err(invalid());
    }
    Ok(Some(
        std::str::from_utf8(record)
            .map_err(|_| invalid())?
            .to_owned(),
    ))
}

// Unlike card::prepare, never initialize a workspace or recreate a missing
// directory. Check each ancestor before accessing the marker or preferences.
fn location(root: &Path) -> io::Result<PathBuf> {
    let mut dir = PathBuf::new();
    for part in root.components() {
        dir.push(part);
        let meta = dir.symlink_metadata()?;
        // macOS maps the system temp directories into /private.
        #[cfg(target_os = "macos")]
        if meta.is_symlink()
            && matches!(dir.to_str(), Some("/var" | "/tmp"))
            && dir.canonicalize()? == Path::new("/private").join(part)
        {
            continue;
        }
        if !meta.is_dir() {
            return Err(invalid());
        }
    }
    let state = root.join("Sinopia");
    if read_file(&root.join(".sinopia-simulator"))?.as_deref() != Some("Sinopia simulator v1\n")
        || !state.symlink_metadata()?.is_dir()
        || !root.join("Books").symlink_metadata()?.is_dir()
    {
        return Err(invalid());
    }
    Ok(state.join(FILE))
}

fn read_origin(path: &Path) -> io::Result<Option<String>> {
    let Some(text) = read_file(path)? else {
        return Ok(None);
    };
    let origin = text
        .strip_prefix(HEADER)
        .and_then(|s| s.strip_suffix('\n'))
        .ok_or_else(invalid)?;
    if bare(origin) != Some(origin) {
        return Err(invalid());
    }
    Ok(Some(origin.to_owned()))
}

pub fn load(root: &Path) -> io::Result<Option<String>> {
    read_origin(&location(root)?)
}

pub fn save(root: &Path, origin: &str) -> io::Result<()> {
    let origin = bare(origin).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Use a bare HTTPS origin or HTTP loopback IP with a port.",
        )
    })?;
    let path = location(root)?;
    let previous = read_origin(&path)?;
    if previous.as_deref() == Some(origin) {
        return Ok(());
    }

    let mut staged = NamedTempFile::new_in(root.join("Sinopia"))?;
    writeln!(staged, "{HEADER}{origin}")?;
    staged.as_file().sync_all()?;
    if previous.is_some() {
        // Replace only a recognized record that still has the old value.
        if load(root)? != previous {
            return Err(invalid());
        }
        staged.persist(path).map_err(|e| e.error)?;
    } else {
        staged.persist_noclobber(path).map_err(|e| e.error)?;
    }
    Ok(())
}

pub fn forget(root: &Path) -> io::Result<()> {
    let path = location(root)?;
    if read_origin(&path)?.is_some() {
        fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::{TempDir, tempdir};

    const SERVER: &str = "https://books.example.invalid";

    fn card() -> io::Result<TempDir> {
        let root = tempdir()?;
        crate::card::prepare(root.path(), None)?;
        Ok(root)
    }

    #[test]
    fn account_free_record_survives_restart_and_is_local_to_one_card() -> io::Result<()> {
        let first = card()?;
        let root = first.path();
        let state = root.join("Sinopia");
        let second = card()?;
        assert_eq!(load(root)?, None);
        forget(root)?;
        assert_eq!(state.read_dir()?.count(), 0);
        save(root, "https://books.example.invalid/")?;
        assert_eq!(state.read_dir()?.count(), 1);
        assert_eq!(
            fs::read(state.join("bookorbit.origin"))?,
            b"Sinopia BookOrbit v1\nhttps://books.example.invalid\n"
        );
        crate::card::prepare(root, None)?;
        assert_eq!(load(root)?.as_deref(), Some(SERVER));
        assert_eq!(load(second.path())?, None);
        assert_eq!(second.path().join("Sinopia").read_dir()?.count(), 0);
        Ok(())
    }

    #[test]
    fn replace_and_forget_leave_other_state_and_unpublished_files_alone() -> io::Result<()> {
        let card = card()?;
        let root = card.path();
        let state = root.join("Sinopia");
        let path = state.join(FILE);
        fs::write(state.join("last.id"), b"9ad7e5a436520384")?;
        fs::write(
            state.join(".tmp-interrupted"),
            format!("{HEADER}{SERVER}\n"),
        )?;
        assert_eq!(load(root)?, None);
        save(root, SERVER)?;
        let mut previous = File::open(&path)?;
        save(root, "http://127.0.0.1:80/")?;
        let mut old = String::new();
        previous.read_to_string(&mut old)?;
        assert_eq!(old, format!("{HEADER}{SERVER}\n"));
        assert_eq!(load(root)?.as_deref(), Some("http://127.0.0.1:80"));
        save(root, "http://[::1]:8123")?;
        assert_eq!(load(root)?.as_deref(), Some("http://[::1]:8123"));
        forget(root)?;
        forget(root)?;
        crate::card::prepare(root, None)?;
        assert_eq!(load(root)?, None);
        assert_eq!(state.read_dir()?.count(), 2);
        assert_eq!(fs::read(state.join("last.id"))?, b"9ad7e5a436520384");
        assert_eq!(
            fs::read_to_string(state.join(".tmp-interrupted"))?,
            format!("{HEADER}{SERVER}\n")
        );
        Ok(())
    }

    #[test]
    fn invalid_input_cannot_replace_a_valid_server_or_leak_into_errors() -> io::Result<()> {
        let card = card()?;
        let root = card.path();
        save(root, SERVER)?;
        for input in [
            "",
            "http://example.invalid",
            "http://localhost:80",
            "http://127.0.0.1",
            "https://user:private@example.invalid",
            "https://private@example.invalid",
            "https://@example.invalid",
            "https://example.invalid/?token=private",
            "https://example.invalid#private",
            "https://example.invalid/api/v1/opds",
            "https://example.invalid/private/..",
            "https://example.invalid//",
            "https://example.invalid\nprivate",
            &"x".repeat(MAX_URL + 1),
        ] {
            let error = save(root, input).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert!(!format!("{error:?}").contains("private"));
            assert_eq!(load(root)?.as_deref(), Some(SERVER));
        }
        assert_eq!(root.join("Sinopia").read_dir()?.count(), 1);
        Ok(())
    }

    fn refused(root: &Path) {
        for error in [
            load(root).unwrap_err(),
            save(root, SERVER).unwrap_err(),
            forget(root).unwrap_err(),
        ] {
            assert!(!format!("{error:?}").contains("private"));
        }
    }

    #[test]
    fn malformed_or_foreign_records_are_never_used_replaced_or_deleted() -> io::Result<()> {
        let card = card()?;
        let path = card.path().join("Sinopia").join(FILE);
        for bytes in [
            &b""[..],
            b"private",
            b"https://books.example.invalid",
            b"Sinopia BookOrbit v2\nhttps://books.example.invalid\n",
            b"Sinopia BookOrbit v1\nhttps://books.example.invalid",
            b"Sinopia BookOrbit v1\nhttps://books.example.invalid\nprivate\n",
            b"Sinopia BookOrbit v1\nhttps://private@books.example.invalid\n",
            b"Sinopia BookOrbit v1\nhttps://books.example.invalid/?private\n",
            b"Sinopia BookOrbit v1\n\xff\n",
        ] {
            fs::write(&path, bytes)?;
            refused(card.path());
            assert_eq!(fs::read(&path)?, bytes);
        }
        File::create(&path)?.set_len(64 << 20)?;
        refused(card.path());
        assert_eq!(path.metadata()?.len(), 64 << 20);
        fs::remove_file(&path)?;
        fs::create_dir(&path)?;
        refused(card.path());
        assert!(path.is_dir());
        Ok(())
    }

    #[test]
    fn never_initializes_or_repairs_a_card() -> io::Result<()> {
        let empty = tempdir()?;
        let root = empty.path();
        refused(root);
        assert_eq!(root.read_dir()?.count(), 0);
        fs::create_dir(root.join("Sinopia"))?;
        fs::create_dir(root.join("Books"))?;
        refused(root);
        fs::write(root.join(".sinopia-simulator"), "Sinopia simulator v2\n")?;
        refused(root);
        assert_eq!(root.join("Sinopia").read_dir()?.count(), 0);
        let card = card()?;
        fs::remove_dir(card.path().join("Sinopia"))?;
        refused(card.path());
        assert!(!card.path().join("Sinopia").exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn reject_linked_folders_markers_and_servers_including_dangling_links() -> io::Result<()> {
        use std::os::unix::fs::symlink;
        let card = card()?;
        let root = card.path();
        let outside = tempdir()?;
        save(root, SERVER)?;
        let alias = outside.path().join("alias");
        symlink(root, &alias)?;
        refused(&alias);
        for name in [".sinopia-simulator", "Sinopia", "Sinopia/bookorbit.origin"] {
            let path = root.join(name);
            let target = outside.path().join("target");
            fs::rename(&path, &target)?;
            symlink(&target, &path)?;
            refused(root);
            assert!(path.is_symlink());
            fs::remove_file(&path)?;
            if target.is_file() {
                fs::hard_link(&target, &path)?;
                refused(root);
                fs::remove_file(&path)?;
            }
            fs::rename(target, path)?;
            assert_eq!(load(root)?.as_deref(), Some(SERVER));
        }
        forget(root)?;
        let path = root.join("Sinopia").join(FILE);
        symlink(outside.path().join("missing"), &path)?;
        refused(root);
        assert!(path.is_symlink());
        Ok(())
    }
}
