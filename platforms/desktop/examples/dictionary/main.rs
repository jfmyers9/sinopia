//! Offline StarDict checks and installation on a mounted device volume.
mod install;
#[cfg(test)]
mod tests;

use sinopia_core::dictionary::StarDict;
use sinopia_storage::FileReader;
use std::{
    env,
    error::Error,
    ffi::OsString,
    fs::{File, Metadata},
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const HELP: &str = "Usage:
  dictionary check FILE.ifo
  dictionary lookup FILE.ifo WORD
  dictionary install FILE.ifo STATE_DIR SLOT

Use matching uncompressed .ifo, .idx and .dict files with 32-bit offsets
and plain UTF-8 definitions (sametypesequence=m). Check validates file
sizes, metadata and the index. Only lookup checks a definition.
Close the reader and keep the files stable during installation.
Choose an empty slot (1 to 4) in an existing state directory.";

// Match sinopia_device's file and allocation limits. StarDict enforces the
// record count and the headword and definition byte limits.
const OPEN_HEAP: usize = 16 * 1024;
const MAX_METADATA: u64 = 8 * 1024;
const MAX_INDEX: u64 = 8 * 1024 * 1024;
const MAX_DATA: u64 = i32::MAX as u64;

struct Source {
    file: File,
    metadata: Metadata,
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    if !a.is_file() || !b.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev() && a.ino() == b.ino()
    }
    #[cfg(not(unix))]
    {
        a.created().ok() == b.created().ok()
            && a.modified().ok() == b.modified().ok()
            && a.len() == b.len()
    }
}

impl Source {
    fn open(path: &Path, limit: u64) -> Result<Self> {
        let before = path.symlink_metadata()?;
        if !before.is_file() {
            return Err("Expected a regular dictionary file without a symbolic link.".into());
        }
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        if !same_file(&before, &metadata) {
            return Err("Dictionary file changed during open.".into());
        }
        if !(1..=limit).contains(&metadata.len()) {
            return Err(format!("Expected a nonempty file of at most {limit} bytes.").into());
        }
        Ok(Self { file, metadata })
    }

    fn reader(&self) -> io::Result<FileReader> {
        self.file.try_clone().map(FileReader::from)
    }
}

struct Set {
    ifo: Source,
    index: Source,
    data: Source,
}

impl Set {
    fn open(path: &Path) -> Result<Self> {
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ifo"))
        {
            return Err("Expected a .ifo file.".into());
        }
        Ok(Self {
            ifo: Source::open(path, MAX_METADATA).map_err(|e| format!("Cannot open .ifo ({e})"))?,
            index: Source::open(&path.with_extension("idx"), MAX_INDEX)
                .map_err(|e| format!("Cannot open .idx ({e})"))?,
            data: Source::open(&path.with_extension("dict"), MAX_DATA)
                .map_err(|e| format!("Cannot open .dict ({e})"))?,
        })
    }

    fn validate(&self) -> Result<(usize, StarDict<FileReader, FileReader>)> {
        let job = StarDict::begin_open(
            self.ifo.reader()?,
            self.index.reader()?,
            self.data.reader()?,
            OPEN_HEAP,
        )?;
        Ok((job.remaining(), job.finish()?))
    }
}

fn run(args: &[OsString]) -> Result<Option<String>> {
    match args {
        [flag] if flag == "--help" || flag == "-h" => Ok(Some(HELP.into())),
        [command, path] if command == "check" => {
            let (words, _) = Set::open(Path::new(path))?.validate()?;
            let noun = if words == 1 { "entry" } else { "entries" };
            Ok(Some(format!(
                "OK. Checked file sizes, metadata and {words} index {noun}. Definitions are checked on lookup."
            )))
        }
        [command, path, word] if command == "lookup" => {
            let word = word.to_str().filter(|s| !s.trim().is_empty()).ok_or(HELP)?;
            let (_, dictionary) = Set::open(Path::new(path))?.validate()?;
            // Never send terminal escape sequences from a definition to stdout.
            Ok(dictionary.lookup(word)?.map(|text| {
                text.replace(|c: char| c.is_control() && !matches!(c, '\n' | '\t'), "�")
            }))
        }
        [command, path, root, slot] if command == "install" => {
            let base = match slot.to_str() {
                Some("1") => "dictionary",
                Some("2") => "dictionary2",
                Some("3") => "dictionary3",
                Some("4") => "dictionary4",
                _ => return Err("Choose slot 1, 2, 3 or 4.".into()),
            };
            let set = Set::open(Path::new(path))?;
            set.validate()?;
            install::copy(&set, Path::new(root), base)?;
            Ok(Some(format!(
                "Installed and verified {base}.ifo, {base}.idx and {base}.dict."
            )))
        }
        _ => Err(HELP.into()),
    }
}

fn execute() -> Result<ExitCode> {
    if let Some(dir) = env::var_os("BUILD_WORKING_DIRECTORY") {
        env::set_current_dir(dir)?;
    }
    let args: Vec<_> = env::args_os().skip(1).take(5).collect();
    let Some(text) = run(&args)? else {
        eprintln!("No definition found.");
        return Ok(ExitCode::from(2));
    };
    writeln!(io::stdout().lock(), "{text}")?;
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match execute() {
        Ok(status) => status,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
