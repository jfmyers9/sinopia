//! Export only an explicit notebook view. Keep any existing document intact
//! until every selected entry is written and the staging file is synced.
use crate::notebook::Entry;
use sinopia_core::BookId;
use std::io::{self, Write};

pub(crate) fn write_entry(
    out: &mut impl Write,
    title: &str,
    id: BookId,
    entry: &Entry,
) -> io::Result<()> {
    let mark = &entry.mark;
    let title = title.replace(['\r', '\n'], " ");
    writeln!(out, "## {title}\n")?;
    let kind = if mark.end.is_some() {
        "Highlight"
    } else {
        "Bookmark"
    };
    write!(out, "{kind} · {} · ", entry.color.label())?;
    if let Some(chapter) = mark.start.chapter {
        write!(out, "Chapter {} · ", u64::from(chapter) + 1)?;
    }
    write!(out, "Byte {}", mark.start.byte_offset)?;
    if let Some(end) = mark.end {
        write!(out, "–{end}")?;
    }
    writeln!(out, " · Book `{id}`\n")?;
    let text = if entry.quote.is_empty() {
        if mark.end.is_some() {
            writeln!(out, "_Preview only. Full text unavailable._\n")?;
        }
        &mark.excerpt
    } else {
        &entry.quote
    };
    for line in text.split('\n') {
        writeln!(out, "> {line}")?;
    }
    if !entry.note.is_empty() {
        writeln!(out, "\n**Note**\n")?;
        for line in entry.note.split('\n') {
            writeln!(out, "{line}")?;
        }
    }
    writeln!(out)
}

use crate::window::WindowView;
use std::{
    fs::File,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

// Capture the destination at confirmation, before a potentially long export.
// Use no-clobber publication when replacing a file was never authorized.
#[derive(PartialEq)]
struct Revision {
    len: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

fn revision(path: &Path) -> io::Result<Option<Revision>> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    let meta = match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => meta,
        Ok(_) => return Err(io::Error::other("Choose a regular file.")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok(Some(Revision {
        len: meta.len(),
        modified: meta.modified()?,
        #[cfg(unix)]
        identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
    }))
}

pub(crate) struct Destination {
    path: PathBuf,
    previous: Option<Revision>,
    temp: NamedTempFile,
}

impl Destination {
    pub(crate) fn new(path: &Path) -> io::Result<Self> {
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            return Err(io::Error::other("Choose a Markdown file ending in .md."));
        }
        let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        Ok(Self {
            path: path.to_owned(),
            previous: revision(path)?,
            temp: NamedTempFile::new_in(dir)?,
        })
    }

    // The panel retains ownership of the staging name. A detached worker
    // has no authority to publish and cannot leave a named draft on quit.
    pub(crate) fn writer(&self) -> io::Result<File> {
        self.temp.reopen()
    }

    pub(crate) fn publish(self) -> io::Result<()> {
        if self.previous != revision(&self.path)? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Destination changed.",
            ));
        }
        if self.previous.is_some() {
            self.temp.persist(&self.path)
        } else {
            self.temp.persist_noclobber(&self.path)
        }
        .map_err(|e| e.error)?;
        Ok(())
    }
}

pub(crate) fn save(view: &(impl WindowView + ?Sized), path: &Path) -> io::Result<usize> {
    if !view.notebook_open() {
        return Err(io::Error::other("Open the notebook first."));
    }
    let dest = Destination::new(path)?;
    let mut writer = dest.writer()?;
    let count = view.notebook_export(&mut writer)?;
    if count == 0 {
        return Err(io::Error::other("No passages to export."));
    }
    writer.sync_all()?;
    drop(writer);
    dest.publish()?;
    Ok(count)
}
