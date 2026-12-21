use super::invalid;
use std::{
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const MARKER: &str = ".sinopia-simulator";
const VERSION: &[u8] = b"Sinopia simulator v1\n";

// Do not let a link in a parent redirect creation of a new workspace.
// macOS itself maps /var and /tmp to /private, including the test tempdir.
fn directories(path: &Path, create: bool) -> io::Result<()> {
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part);
        match current.symlink_metadata() {
            Ok(m) if m.is_dir() => {}
            #[cfg(target_os = "macos")]
            Ok(m)
                if m.is_symlink()
                    && matches!(current.to_str(), Some("/var" | "/tmp"))
                    && current.canonicalize()? == Path::new("/private").join(part) => {}
            Ok(_) => return Err(invalid("Expected a directory without symbolic links")),
            Err(e) if create && e.kind() == io::ErrorKind::NotFound => fs::create_dir(&current)?,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn regular(meta: &Metadata) -> io::Result<()> {
    if !meta.is_file() {
        return Err(invalid("Expected a regular file without symbolic links"));
    }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(meta) > 1 {
        return Err(invalid("Hard links are not allowed on the virtual card"));
    }
    Ok(())
}

pub(super) fn open_file(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        directories(parent, false)?;
    }
    regular(&path.symlink_metadata()?)?;
    File::open(path)
}

// Reader adapters write directly to existing state paths. Check descendants
// too, so a linked save or settings subdirectory cannot escape the workspace.
fn check_tree(dir: &Path, depth: usize) -> io::Result<()> {
    if !dir.symlink_metadata()?.is_dir() {
        return Err(invalid("Expected a virtual card directory"));
    }
    for entry in dir.read_dir()? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_dir() && depth > 0 {
            check_tree(&entry.path(), depth - 1)?;
        } else {
            regular(&meta)?;
        }
    }
    Ok(())
}

/// An empty directory may be initialized. Otherwise require the complete,
/// versioned simulator layout before passing any paths to device adapters.
pub(super) fn inspect(root: &Path) -> io::Result<bool> {
    directories(root, true)?;
    let mut empty = true;
    for entry in root.read_dir()? {
        empty = false;
        let name = entry?.file_name();
        if !matches!(name.to_str(), Some(MARKER | "Books" | "Sinopia")) {
            return Err(invalid(
                "Choose an empty directory or a simulator workspace",
            ));
        }
    }
    if empty {
        return Ok(true);
    }
    let marker = open_file(&root.join(MARKER)).map_err(|_| {
        invalid("Missing simulator marker. Choose an empty directory, never a reader folder")
    })?;
    let mut bytes = [0; VERSION.len()];
    if marker.metadata()?.len() != VERSION.len() as u64
        || (&marker).read_exact(&mut bytes).is_err()
        || bytes != VERSION
    {
        return Err(invalid("Unrecognized simulator marker"));
    }
    check_tree(&root.join("Books"), 0)?;
    check_tree(&root.join("Sinopia"), 1)?;
    Ok(false)
}

pub(super) fn initialize(root: &Path) -> io::Result<()> {
    fs::create_dir(root.join("Books"))?;
    fs::create_dir(root.join("Sinopia"))?;
    let mut marker = File::create_new(root.join(MARKER))?;
    marker.write_all(VERSION)?;
    marker.sync_all()
}
