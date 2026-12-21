//! Read-only discovery while the simulator owns the card and the adapter is
//! stopped. A filename is a location, never evidence of a matching save.
use sinopia_core::{BookId, EpubError, EpubLimits, Publication};
use sinopia_storage::{FileReader, record};
use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    path::{Path, PathBuf},
};

const MAX_ENTRIES: usize = 256;
const MAX_EPUBS: usize = 64;
const MAX_BYTES: u64 = 64 << 20; // Same as card import and sync::local.

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

// Check parents too. card::prepare would create directories, so we can't
// use it here. On macOS /var and /tmp are standard aliases under /private.
fn directory(path: &Path) -> io::Result<()> {
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part);
        let meta = current.symlink_metadata()?;
        #[cfg(target_os = "macos")]
        if meta.is_symlink()
            && matches!(current.to_str(), Some("/var" | "/tmp"))
            && current.canonicalize()? == Path::new("/private").join(part)
        {
            continue;
        }
        if !meta.is_dir() {
            return Err(invalid("Use a simulator folder without links."));
        }
    }
    Ok(())
}

fn regular(path: &Path) -> io::Result<Option<Metadata>> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&meta) > 1 {
        return Ok(None);
    }
    Ok(meta.is_file().then_some(meta))
}

// Both primary positions (at most 33 bytes) and the recent ID list fit.
fn small_record(path: &Path) -> io::Result<Option<String>> {
    let Some(meta) = regular(path)? else {
        return Ok(None);
    };
    if !(1..=64).contains(&meta.len()) {
        return Ok(None);
    }
    let mut bytes = [0; 64];
    let record = &mut bytes[..meta.len() as usize];
    let mut file = File::open(path)?;
    file.read_exact(record)?;
    if file.read(&mut [0])? != 0 {
        return Err(invalid("Card changed while reading. Try again."));
    }
    Ok(std::str::from_utf8(record).ok().map(str::to_owned))
}

fn preferred(state: &Path) -> Vec<BookId> {
    let mut ids = Vec::with_capacity(5);
    // Only hints. Ignore malformed or unreadable records and never use
    // last.txt, which may be stale after a move or contain an arbitrary path.
    for (name, limit) in [("last.id", 16), ("recent.ids", 64)] {
        let Ok(Some(value)) = small_record(&state.join(name)) else {
            continue;
        };
        if value.len() <= limit
            && value.len().is_multiple_of(16)
            && value.bytes().all(|b| b.is_ascii_hexdigit())
        {
            let lower = value.to_ascii_lowercase();
            for at in (0..lower.len()).step_by(16) {
                ids.extend(BookId::from_key(&lower[at..at + 16]));
            }
        }
    }
    ids
}

fn label(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}'
                    | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(64)
        .collect::<String>()
        .trim()
        .to_owned()
}

struct Choice {
    id: BookId,
    title: String,
    path: PathBuf,
}

// Preflight before decoding any packages. A truncated listing might hide
// another match for the same primary position.
fn candidates(books: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    paths
        .try_reserve_exact(MAX_EPUBS)
        .map_err(|_| io::ErrorKind::OutOfMemory)?;
    for (index, entry) in fs::read_dir(books)?.enumerate() {
        if index >= MAX_ENTRIES {
            return Err(invalid("Reduce Books to at most 256 directory entries."));
        }
        let entry = entry?;
        let path = entry.path();
        if entry.file_name().as_encoded_bytes().starts_with(b".")
            || !path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("epub"))
        {
            continue;
        }
        let Some(meta) = regular(&path)? else {
            continue;
        };
        if meta.len() > MAX_BYTES {
            return Err(invalid("Move EPUBs larger than 64 MiB out of Books."));
        }
        if paths.len() == MAX_EPUBS {
            return Err(invalid("Reduce Books to at most 64 EPUBs for sync."));
        }
        paths.push(path);
    }
    paths.sort_unstable();
    Ok(paths)
}

fn has_position(state: &Path, book: &Publication<'_>) -> io::Result<bool> {
    let path = state.join(format!("{}.position", book.book_id()));
    let Some(text) = small_record(&path)? else {
        return Ok(false);
    };
    let Some(position) = record::decode(&text) else {
        return Ok(false);
    };
    Ok(record::encode(position) == text
        && position
            .chapter
            .is_some_and(|n| (n as usize) < book.spine().len()))
}

/// Return display labels and exact local paths. Never scan state for possible
/// filenames, migrate a legacy save, recover a backup or choose between two
/// archives sharing a save. The sync review reopens and verifies the passage.
pub fn saved(root: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    discover(root, true)
}

/// An explicit sync session can receive progress before the first local turn.
/// Apply the same ambiguity and resource limits as a manual review.
pub(super) fn available(root: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    discover(root, false)
}

fn discover(root: &Path, saved_only: bool) -> io::Result<Vec<(String, PathBuf)>> {
    let books = root.join("Books");
    let state = root.join("Sinopia");
    directory(&books)?;
    directory(&state)?;
    let paths = candidates(&books)?;

    let mut choices: Vec<Choice> = Vec::new();
    choices
        .try_reserve_exact(paths.len())
        .map_err(|_| io::ErrorKind::OutOfMemory)?;
    for path in paths {
        // Recheck the candidate just before opening. Preflight and decoding
        // can be separated by the time needed to inspect dozens of books.
        if regular(&path)?.is_none_or(|meta| meta.len() > MAX_BYTES) {
            return Err(invalid("Books changed during discovery. Try again."));
        }
        let source = FileReader::from(File::open(&path)?);
        let book = match Publication::with_limits(source, EpubLimits::embedded()) {
            Ok(book) => book,
            Err(EpubError::Storage(_)) => {
                return Err(invalid("Cannot read a book. Check the virtual card."));
            }
            Err(_) => continue,
        };
        let id = book.book_id();
        if saved_only && !has_position(&state, &book)? {
            continue;
        }
        if choices.iter().any(|choice| choice.id == id) {
            // Even a harmless repack can have a different KOReader digest.
            return Err(invalid(
                "Multiple EPUBs share a saved position. Keep only one copy in Books.",
            ));
        }
        let mut title = label(book.title());
        if title.is_empty() {
            title = entry_name(&path);
        }
        choices.push(Choice { id, title, path });
    }

    let recent = preferred(&state);
    let rank = |id| {
        recent
            .iter()
            .position(|&saved| saved == id)
            .unwrap_or(usize::MAX)
    };
    choices.sort_unstable_by(|a, b| {
        rank(a.id)
            .cmp(&rank(b.id))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.path.cmp(&b.path))
    });
    let mut result = Vec::new();
    result
        .try_reserve_exact(choices.len())
        .map_err(|_| io::ErrorKind::OutOfMemory)?;
    // Number the menu when a title is ambiguous. The prefix stays visible
    // even if two long filenames truncate to the same text on a small panel.
    let number = choices
        .iter()
        .enumerate()
        .any(|(i, choice)| choices[..i].iter().any(|other| other.title == choice.title));
    for (i, choice) in choices.into_iter().enumerate() {
        let title = if number {
            format!("{}. {} · {}", i + 1, entry_name(&choice.path), choice.title)
        } else {
            choice.title
        };
        result.push((title, choice.path));
    }
    Ok(result)
}

fn entry_name(path: &Path) -> String {
    let name = label(&path.file_stem().unwrap_or_default().to_string_lossy());
    if name.is_empty() {
        "Untitled".into()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::{TempDir, tempdir};

    const SAMPLE: &[u8] = include_bytes!("../../../tests/fixtures/the-tide-clock.epub");
    const PRIMARY: &str = "Sinopia/9ad7e5a436520384.position";
    const POSITION: &str = "2:1:439";

    fn card() -> io::Result<TempDir> {
        let root = tempdir()?;
        fs::create_dir(root.path().join("Books"))?;
        fs::create_dir(root.path().join("Sinopia"))?;
        fs::write(root.path().join("Books/sample.epub"), SAMPLE)?;
        Ok(root)
    }

    #[test]
    fn discover_real_sd_and_kindle_turns_after_rename() -> io::Result<()> {
        use crate::{Device, Key, run};
        struct Panel;
        impl sinopia_core::Display for Panel {
            type Error = io::Error;
            fn present(&mut self, _: &sinopia_core::Frame) -> io::Result<()> {
                Ok(())
            }
        }
        for (device, keys) in [
            (Device::X4Pro, &[Key::Down][..]),
            (Device::Pw5, &[Key::Select, Key::Right][..]),
        ] {
            let root = card()?;
            let root = root.path();
            run(device, root, &mut Panel, keys.iter().copied())?;
            assert_eq!(fs::read(root.join(PRIMARY))?, b"2:1:0");
            let renamed = root.join("Books/Moved.epub");
            fs::rename(root.join("Books/sample.epub"), &renamed)?;
            assert_eq!(saved(root)?, [("The Tide Clock".into(), renamed)]);
            assert_eq!(fs::read(root.join(PRIMARY))?, b"2:1:0");
        }
        Ok(())
    }

    #[test]
    fn labels_are_bounded_and_single_line() {
        assert_eq!(label("  A\r\nB\u{202e}\u{001b}\u{2028}C  "), "A  B C");
        assert_eq!(label(&"海".repeat(1024)), "海".repeat(64));
    }

    #[test]
    fn bounded_heap_at_the_epub_limit_without_saves() -> io::Result<()> {
        let root = card()?;
        let root = root.path();
        for n in 1..MAX_EPUBS {
            fs::write(root.join(format!("Books/{n}.epub")), SAMPLE)?;
        }
        // Measure live Rust allocations, excluding fixture construction,
        // stack space, filesystem cache and allocator overhead.
        let measured = allocation_counter::measure(|| assert!(saved(root).unwrap().is_empty()));
        println!("64 unsaved EPUBs peak heap {} bytes", measured.bytes_max);
        assert!(measured.bytes_max < 256 << 10);
        assert_eq!(fs::read_dir(root.join("Sinopia"))?.count(), 0);
        Ok(())
    }

    #[test]
    fn renamed_book_matches_only_its_primary_save() -> io::Result<()> {
        let root = card()?;
        let root = root.path();
        let path = root.join("Books/renamed.EPUB");
        fs::rename(root.join("Books/sample.epub"), &path)?;
        fs::write(root.join("Sinopia/last.txt"), "../../other.epub")?;
        fs::write(root.join("Sinopia/0000000000000000.position"), POSITION)?;
        fs::write(root.join(PRIMARY), POSITION)?;
        fs::write(root.join("Books/.hidden.epub"), SAMPLE)?;
        fs::write(root.join("Books/broken.epub"), "not an EPUB")?;
        fs::write(root.join("Books/other.txt"), SAMPLE)?;
        fs::create_dir(root.join("Books/sub"))?;
        fs::write(root.join("Books/sub/duplicate.epub"), SAMPLE)?;
        assert_eq!(saved(root)?, [("The Tide Clock".into(), path)]);
        assert_eq!(fs::read_to_string(root.join(PRIMARY))?, POSITION);
        assert_eq!(fs::read_dir(root.join("Sinopia"))?.count(), 3);
        Ok(())
    }

    #[test]
    fn never_recovers_or_migrates_an_invalid_or_missing_primary() -> io::Result<()> {
        let root = card()?;
        let root = root.path();
        assert!(saved(root)?.is_empty());
        let path = root.join(PRIMARY);
        fs::write(path.with_extension("bak"), POSITION)?;
        fs::write(path.with_extension("new"), POSITION)?;
        assert!(saved(root)?.is_empty());
        assert!(!path.exists());
        for value in [
            "",
            "1:1:439",
            "1:-:0",
            "2:01:439",
            "2:1:+439",
            "2:3:0",
            "2:1:439\n",
            "2:1:18446744073709551616",
        ] {
            fs::write(&path, value)?;
            assert!(saved(root)?.is_empty(), "{value:?}");
            assert_eq!(fs::read_to_string(&path)?, value);
        }
        File::create(&path)?.set_len(1 << 20)?;
        assert!(saved(root)?.is_empty());
        assert_eq!(path.metadata()?.len(), 1 << 20);
        Ok(())
    }

    #[test]
    fn ambiguous_save_cannot_pick_an_arbitrary_copy_or_repack() -> io::Result<()> {
        let root = card()?;
        let root = root.path();
        let copy = root.join("Books/other.epub");
        fs::write(&copy, SAMPLE)?;
        assert!(saved(root)?.is_empty());
        assert!(
            available(root)
                .unwrap_err()
                .to_string()
                .contains("one copy")
        );
        fs::write(root.join(PRIMARY), POSITION)?;
        fs::write(root.join("Sinopia/last.txt"), "sample.epub")?;
        assert!(saved(root).unwrap_err().to_string().contains("one copy"));
        let mut repack = SAMPLE[..SAMPLE.len() - 2].to_vec();
        repack.extend_from_slice(b"\x01\x00x"); // ZIP comment, same BookId.
        fs::write(&copy, repack)?;
        assert!(saved(root).is_err());
        fs::remove_file(copy)?;
        assert_eq!(saved(root)?.len(), 1);
        Ok(())
    }

    #[test]
    fn same_title_different_editions_and_device_preferences() -> io::Result<()> {
        let root = card()?;
        let root = root.path();
        let state = root.join("Sinopia");
        let first = root.join("Books/sample.epub");
        let second = root.join("Books/another.epub");
        // Replace one word in the stored first chapter and update both ZIP
        // CRC fields. The title stays the same while the BookId changes.
        let mut edition = SAMPLE.to_vec();
        let at = edition.windows(7).position(|s| s == b"harbour").unwrap();
        edition[at..at + 7].copy_from_slice(b"harbors");
        for _ in 0..2 {
            let at = edition
                .windows(4)
                .position(|s| s == 0x43ec2e47u32.to_le_bytes())
                .unwrap();
            edition[at..at + 4].copy_from_slice(&0xfd6c0638u32.to_le_bytes());
        }
        let publication = Publication::open(edition.as_slice()).unwrap();
        assert!(publication.open_chapter(0).unwrap().is_some());
        let other = publication.book_id();
        fs::write(&second, &edition)?;
        fs::write(root.join(PRIMARY), POSITION)?;
        fs::write(state.join(format!("{other}.position")), POSITION)?;
        let menu = saved(root)?;
        assert_eq!(menu.len(), 2);
        assert_eq!(menu[0].1, second);
        assert_ne!(menu[0].0, menu[1].0);
        fs::write(state.join("recent.ids"), format!("9ad7e5a436520384{other}"))?;
        assert_eq!(saved(root)?[0].1, first);
        fs::write(state.join("last.id"), other.to_string())?;
        assert_eq!(saved(root)?[0].1, second);
        fs::write(state.join("last.id"), "bad")?;
        fs::write(state.join("recent.ids"), "9ad7e5a436520384bad")?;
        assert_eq!(saved(root)?, menu);
        Ok(())
    }

    #[test]
    fn refuse_a_partial_listing_at_each_bound() -> io::Result<()> {
        let root = card()?;
        let root = root.path();
        let books = root.join("Books");
        fs::write(root.join(PRIMARY), POSITION)?;
        for n in 1..MAX_EPUBS {
            fs::write(books.join(format!("{n}.epub")), b"broken")?;
        }
        assert_eq!(saved(root)?.len(), 1);
        let extra = books.join("extra.epub");
        File::create(&extra)?;
        assert!(saved(root).unwrap_err().to_string().contains("64 EPUBs"));
        fs::remove_file(extra)?;
        File::create(books.join("1.epub"))?.set_len(MAX_BYTES + 1)?;
        assert!(saved(root).unwrap_err().to_string().contains("64 MiB"));
        fs::write(books.join("1.epub"), b"broken")?;
        for n in MAX_EPUBS..MAX_ENTRIES {
            File::create(books.join(format!("{n}.txt")))?;
        }
        assert_eq!(saved(root)?.len(), 1);
        File::create(books.join("extra.txt"))?;
        assert!(saved(root).unwrap_err().to_string().contains("256"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn reject_redirects_and_never_follow_book_or_position_links() -> io::Result<()> {
        use std::os::unix::fs::symlink;
        let outside = tempdir()?;
        let card = card()?;
        let root = card.path();
        let external = outside.path().join("save");
        fs::write(&external, POSITION)?;
        symlink(&external, root.join(PRIMARY))?;
        assert!(saved(root)?.is_empty());
        fs::remove_file(root.join(PRIMARY))?;
        fs::write(root.join(PRIMARY), POSITION)?;
        let path = root.join("Books/sample.epub");
        let other = outside.path().join("other.epub");
        fs::rename(&path, &other)?;
        symlink(&other, &path)?;
        assert!(saved(root)?.is_empty());
        let alias = outside.path().join("alias");
        symlink(root, &alias)?;
        assert!(saved(&alias).is_err());
        for dir in ["Books", "Sinopia"] {
            let original = root.join(dir);
            let moved = outside.path().join(dir);
            fs::rename(&original, &moved)?;
            symlink(&moved, &original)?;
            assert!(saved(root).is_err());
            fs::remove_file(&original)?;
            fs::rename(moved, original)?;
        }
        Ok(())
    }
}
