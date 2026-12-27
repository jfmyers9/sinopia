//! Install validates the staged bytes. One worker copies one file at a time
//! and rejects truncation, growth or replacement before publishing anything.
use super::{FONT_BYTES, Kind, regular_size};
use sinopia_core::{Frame, PixelFormat, ReadAt, TextReader, TextStyle, dictionary::StarDict};
use sinopia_storage::FileReader;
use std::{
    fs::{File, Metadata},
    io::{self, BufRead, BufReader, Error, ErrorKind, Read, Write},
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
    let data = FileReader::from(File::open(path.with_extension("dict"))?);
    let idx = path.with_extension("idx");
    let job = StarDict::begin_open(
        FileReader::from(File::open(path)?),
        FileReader::from(File::open(&idx)?),
        data,
        16 << 10,
    )
    .map_err(Error::other)?;
    let count = job.remaining();
    job.finish().map_err(Error::other)?;
    // StarDict checks headword order and index structure, but deliberately
    // defers checking data slices to lookup. Verify them now, one at a time.
    let data = FileReader::from(File::open(path.with_extension("dict"))?);
    let mut index = BufReader::new(File::open(idx)?);
    let mut scratch = [0; 8192];
    let mut budget = 256usize << 20;
    let bad = || Error::other("Invalid StarDict definition. Use uncompressed plain UTF-8 text.");
    for _ in 0..count {
        let skipped = index.skip_until(0)?;
        if !(2..=256).contains(&skipped) {
            return Err(bad());
        }
        let mut number = [0; 4];
        index.read_exact(&mut number)?;
        let offset = u64::from(u32::from_be_bytes(number));
        index.read_exact(&mut number)?;
        let len = u32::from_be_bytes(number) as usize;
        budget = budget
            .checked_sub(len)
            .ok_or_else(|| Error::other("Definition scan exceeds 256 MiB."))?;
        let bytes = scratch.get_mut(..len).ok_or_else(bad)?;
        data.read_exact_at(offset, bytes).map_err(|_| bad())?;
        let value = std::str::from_utf8(bytes).map_err(|_| bad())?;
        if value.trim().is_empty() || value.contains('\0') {
            return Err(bad());
        }
    }
    Ok(())
}
