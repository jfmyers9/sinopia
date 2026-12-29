//! Install validates the staged bytes. One worker copies one file at a time
//! and rejects truncation, growth or replacement before publishing anything.
use super::{FONT_BYTES, Kind, regular_size};
use sinopia_core::{Frame, PixelFormat, TextReader, TextStyle, dictionary::StarDict};
use sinopia_storage::FileReader;
use std::{
    fs::{File, Metadata},
    io::{self, Error, ErrorKind, Read, Write},
    path::Path,
};

fn same_file(before: &Metadata, after: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.dev() != after.dev() || before.ino() != after.ino() {
            return false;
        }
    }
    before.is_file()
        && after.is_file()
        && before.len() == after.len()
        && before.modified().ok() == after.modified().ok()
}

pub(super) fn copy(source: &Path, target: &Path, limit: u64) -> io::Result<()> {
    let expected = regular_size(source, limit)?;
    let before = source.symlink_metadata()?;
    let mut input = File::open(source)?;
    let changed = || Error::other("The source changed. Try installing it again.");
    if !same_file(&before, &input.metadata()?) || before.len() != expected {
        return Err(changed());
    }
    let mut out = File::create_new(target)?;
    let n = io::copy(&mut (&mut input).take(limit + 1), &mut out)?;
    if n != expected
        || !same_file(&before, &input.metadata()?)
        || !same_file(&before, &source.symlink_metadata()?)
    {
        return Err(changed());
    }
    out.flush()?;
    out.sync_all()
}

pub(super) fn check(kind: Kind, path: &Path) -> io::Result<()> {
    match kind {
        Kind::Font => font(path),
        Kind::Dictionary => dictionary(path),
    }
}

fn font(path: &Path) -> io::Result<()> {
    let len = regular_size(path, FONT_BYTES)? as usize;
    let mut data = Vec::new();
    data.try_reserve_exact(len)
        .map_err(|_| ErrorKind::OutOfMemory)?;
    data.resize(len, 0);
    File::open(path)?.read_exact(&mut data)?;
    let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48000)
        .map_err(|_| ErrorKind::OutOfMemory)?;
    TextReader::new("Sinopia", &data, &frame, TextStyle::new(24))
        .map_err(|_| Error::other("This font could not be used to lay out text."))?;
    Ok(())
}

fn dictionary(path: &Path) -> io::Result<()> {
    let open = |ext: &str| File::open(path.with_extension(ext)).map(FileReader::from);
    let parts = super::components(path)?;
    let mut job = StarDict::begin_open(open("ifo")?, open("idx")?, open(parts[2].0)?, 64 << 10)
        .map_err(Error::other)?;
    if parts.len() == 4 {
        job = job.with_synonyms(open("syn")?).map_err(Error::other)?;
    }
    job.finish()
        .and_then(|dict| dict.validate_definitions(256 << 20))
        .map_err(Error::other)
}
