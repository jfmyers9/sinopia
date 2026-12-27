//! Export only an explicit notebook view. Keep any existing document intact
//! until every selected entry is written and the staging file is synced.
use crate::notebook::Entry;
use sinopia_core::BookId;
use std::{
    fs::File,
    io::{self, Write},
};

pub(crate) fn write_entry(
    out: &mut File,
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

#[cfg(any(target_os = "macos", test))]
pub(crate) fn save(
    view: &dyn crate::window::WindowView,
    path: &std::path::Path,
) -> io::Result<usize> {
    if !view.notebook_open()
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    {
        return Err(io::Error::other("Choose a Markdown file ending in .md."));
    }
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if path.symlink_metadata().is_ok_and(|meta| !meta.is_file()) {
        return Err(io::Error::other("Choose a regular file."));
    }
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    let count = view.notebook_export(temp.as_file_mut())?;
    if count == 0 {
        return Err(io::Error::other("No passages to export."));
    }
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(count)
}
