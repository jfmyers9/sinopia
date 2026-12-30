//! Single writer. The host commits the legacy size first. This supplementary
//! record is usable only for that size and book, even after FAT recovery.
//! Format: "1 <book> <serif|sans> <size> <margin> <gap> <checksum>\n".
//! Version 2 stores a PackedType in 64 ASCII bytes including checksum.
//! Version 3 retains that bound for basic settings above 255 pixels by
//! shortening the built-in face field. The FAT helper reads at most 65 bytes
//! per candidate, syncs .new and keeps the last valid record as .bak.
use super::PackedType;
use sinopia_core::{
    BookId, TextStyle,
    controls::{TypeSettings, type_draft::TypeDraft},
};
use sinopia_storage::fat;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

// FNV-1a over the fields through the gap, for accidental damage.
fn checksum(fields: &str) -> u32 {
    fields.bytes().fold(0x811c9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x01000193)
    })
}

fn decode(text: &str) -> Option<([u8; 16], TypeDraft, bool)> {
    let (fields, check) = text.strip_suffix('\n')?.rsplit_once(' ')?;
    if check.len() != 8
        || !check.bytes().all(|b| b.is_ascii_hexdigit())
        || u32::from_str_radix(check, 16).ok()? != checksum(fields)
    {
        return None;
    }
    let mut parts = fields.split(' ');
    let version = parts.next()?;
    let id: [u8; 16] = parts.next()?.as_bytes().try_into().ok()?;
    if !id.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    if matches!(version, "2" | "3") {
        let packed = PackedType::read(parts.next()?, version == "3")?;
        if parts.next().is_some() || packed.face > 1 || packed.style.font_size == 0 || packed.quiet
        {
            return None;
        }
        return Some((
            id,
            TypeDraft {
                settings: TypeSettings {
                    font: packed.face as usize,
                    style: packed.style,
                },
                layout: packed.layout,
                justified: packed.justified,
            },
            true,
        ));
    }
    if version != "1" {
        return None;
    }
    let font = match parts.next()? {
        "serif" => 0,
        "sans" => 1,
        _ => return None,
    };
    let mut pixels = || {
        let field = parts.next()?;
        if field.len() > 5 || !field.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        field.parse::<u16>().ok()
    };
    let style = TextStyle {
        font_size: pixels()?,
        margin: pixels()?,
        line_gap: pixels()?,
    };
    (style.font_size != 0 && parts.next().is_none()).then_some((
        id,
        TypeDraft {
            settings: TypeSettings { font, style },
            layout: Default::default(),
            justified: false,
        },
        false,
    ))
}

// The host supplies a trusted root. Check its typography directory and
// each file the FAT helper can touch, especially before truncating .new.
// ESP-IDF's FAT volume has no links and does not require lstat support.
#[cfg(not(target_os = "espidf"))]
fn check_path(path: &Path, directory: bool, writing: bool) -> io::Result<()> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(unix)]
    if !directory && std::os::unix::fs::MetadataExt::nlink(&meta) > 1 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if writing && meta.permissions().readonly() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn record_path(root: &Path, book: BookId, writing: bool) -> io::Result<PathBuf> {
    let dir = root.join("typography");
    let path = dir.join(format!("{book}.txt"));
    #[cfg(not(target_os = "espidf"))]
    {
        check_path(&dir, true, writing)?;
        check_path(&path, false, writing)?;
        check_path(&path.with_extension("bak"), false, writing)?;
        if writing {
            check_path(&path.with_extension("new"), false, true)?;
        }
    }
    if writing {
        fs::create_dir_all(dir)?;
    }
    Ok(path)
}

/// Read without repairing or migrating anything. A valid but mismatched
/// primary never resurrects a backup with an earlier size.
pub fn load(root: &Path, book: BookId, size: u16) -> TypeSettings {
    load_draft(root, book, size, false).settings
}

pub fn load_draft(root: &Path, book: BookId, size: u16, justified: bool) -> TypeDraft {
    if let Ok(path) = record_path(root, book, false)
        && let Ok(Some((id, mut draft, explicit))) = fat::load(&path, decode)
        && id == book.to_string().as_bytes()
        && draft.settings.style.font_size == size
    {
        if !explicit {
            draft.justified = justified
        }
        return draft;
    }
    TypeDraft {
        settings: TypeSettings {
            font: 0,
            style: TextStyle::new(size),
        },
        layout: Default::default(),
        justified,
    }
}

/// A compact editor only changes the basic fields. Retain the extended
/// record when this book was previously edited on a touch host.
pub fn save_compact(root: &Path, book: BookId, draft: TypeDraft) -> io::Result<()> {
    if let Some((id, _, true)) = fat::load(&record_path(root, book, false)?, decode)?
        && id == book.to_string().as_bytes()
    {
        save_draft(root, book, draft)
    } else {
        save(root, book, draft.settings)
    }
}

/// The two built-in faces have fixed keys 0 (serif) and 1 (sans).
pub fn save_draft(root: &Path, book: BookId, draft: TypeDraft) -> io::Result<()> {
    if draft.settings.font > 1 || draft.settings.style.font_size == 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let style = draft.settings.style;
    let wide = style.font_size > 255 || style.margin > 255 || style.line_gap > 255;
    let packed = PackedType {
        face: draft.settings.font as u64,
        style: draft.settings.style,
        layout: draft.layout,
        justified: draft.justified,
        quiet: false,
    }
    .write(wide)
    .ok_or(io::ErrorKind::InvalidInput)?;
    let version = if wide { 3 } else { 2 };
    let fields = format!("{version} {book} {packed}");
    let record = format!("{fields} {:08x}\n", checksum(&fields));
    fat::save(&record_path(root, book, true)?, &record, decode)
}

/// Save after successful display and legacy size commit. Hosts enforce
/// their own panel limits. Spacing may be zero and size must be positive.
pub fn save(root: &Path, book: BookId, settings: TypeSettings) -> io::Result<()> {
    let face = match settings.font {
        0 => "serif",
        1 => "sans",
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    let TextStyle {
        font_size,
        margin,
        line_gap,
    } = settings.style;
    if font_size == 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let fields = format!("1 {book} {face} {font_size} {margin} {line_gap}");
    let record = format!("{fields} {:08x}\n", checksum(&fields));
    fat::save(&record_path(root, book, true)?, &record, decode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::{Frame, Publication, TextReader};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct State(PathBuf);

    impl State {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "sinopia-typography-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn record(&self, book: BookId) -> PathBuf {
            self.0.join("typography").join(format!("{book}.txt"))
        }
    }

    impl Drop for State {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn book() -> BookId {
        let epub = include_bytes!("../../../sinopia-core/tests/fixtures/the-tide-clock.epub");
        Publication::open(&epub[..]).unwrap().book_id()
    }

    fn settings(font: usize, font_size: u16, margin: u16, line_gap: u16) -> TypeSettings {
        TypeSettings {
            font,
            style: TextStyle {
                font_size,
                margin,
                line_gap,
            },
        }
    }

    fn legacy(size: u16) -> TypeSettings {
        TypeSettings {
            font: 0,
            style: TextStyle::new(size),
        }
    }

    #[test]
    fn extended_record_migrates_only_on_apply_and_recovers_the_legacy_backup() {
        let state = State::new();
        let id = book();
        let basic = settings(1, 42, 52, 10);
        save(&state.0, id, basic).unwrap();
        let old = fs::read(state.record(id)).unwrap();
        let mut draft = load_draft(&state.0, id, 42, true);
        assert_eq!(draft.settings, basic);
        assert!(draft.justified);
        assert_eq!(fs::read(state.record(id)).unwrap(), old);
        draft.layout.left = Some(0);
        draft.layout.bottom = Some(240);
        draft.layout.bold = true;
        draft.layout.hyphenate = true;
        draft.layout.indent = 75;
        draft.layout.paragraph_gap = 17;
        save_draft(&state.0, id, draft).unwrap();
        assert_eq!(fs::metadata(state.record(id)).unwrap().len(), 64);
        assert_eq!(load_draft(&state.0, id, 42, false), draft);
        assert_eq!(load(&state.0, id, 42), basic);
        assert_eq!(load(&state.0, id, 43), legacy(43));
        draft.layout.top = Some(255);
        assert!(save_draft(&state.0, id, draft).is_err());
        fs::write(state.record(id), "torn").unwrap();
        let restored = load_draft(&state.0, id, 42, false);
        assert_eq!(restored.settings, basic);
        assert!(!restored.justified && !restored.layout.bold);
        draft.layout.top = None;
        save_draft(&state.0, id, draft).unwrap();
        draft.settings.style.font_size = 43;
        save_compact(&state.0, id, draft).unwrap();
        assert_eq!(load_draft(&state.0, id, 43, false), draft);
        draft.settings = settings(1, 300, 420, 512);
        save_compact(&state.0, id, draft).unwrap();
        assert_eq!(fs::metadata(state.record(id)).unwrap().len(), 64);
        assert_eq!(load_draft(&state.0, id, 300, false), draft);
    }

    #[test]
    fn legacy_size_wins_and_loading_never_creates_or_rewrites_state() {
        let state = State::new();
        let id = book();
        let path = state.record(id);
        assert_eq!(load(&state.0, id, 42), legacy(42));
        assert!(!path.parent().unwrap().exists());

        let sans = settings(1, 24, 31, 7);
        save(&state.0, id, sans).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "1 9ad7e5a436520384 sans 24 31 7 8a6db9f9\n"
        );
        assert_eq!(load(&state.0, id, 24), sans);
        // The legacy write succeeded but the supplementary save never ran.
        assert_eq!(load(&state.0, id, 25), legacy(25));
        assert_eq!(load(&state.0, id, 24), sans);
        assert!(!path.with_extension("bak").exists());
        let serif = settings(0, 25, 0, 0);
        save(&state.0, id, serif).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains(" serif "));
        assert_eq!(load(&state.0, id, 25), serif);
        // Rolling back only the legacy size must not resurrect .bak.
        assert_eq!(load(&state.0, id, 24), legacy(24));
    }

    #[test]
    fn books_sizes_positions_and_statistics_are_isolated() {
        let state = State::new();
        let a = book();
        let frame = Frame::new(320, 480, 153600).unwrap();
        let b = TextReader::new(
            "Another book",
            super::super::SANS,
            &frame,
            TextStyle::new(24),
        )
        .unwrap()
        .book_id();
        let mut protected = Vec::new();
        for name in [
            format!("sizes/{a}.txt"),
            format!("{a}.position"),
            format!("statistics/{a}.txt"),
        ] {
            let path = state.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            for file in [
                path.clone(),
                path.with_extension("new"),
                path.with_extension("bak"),
            ] {
                fs::write(&file, b"24").unwrap();
                protected.push(file);
            }
        }
        save(&state.0, a, settings(1, 24, 10, 2)).unwrap();
        assert_eq!(load(&state.0, b, 24), legacy(24));
        save(&state.0, b, settings(0, 24, 12, 0)).unwrap();
        for size in [1, 11, 12, 24, 42, 44, 64, 65, 96] {
            let value = settings(1, size, 4, 0);
            save(&state.0, a, value).unwrap();
            assert_eq!(load(&state.0, a, size), value);
        }
        assert_eq!(load(&state.0, b, 24), settings(0, 24, 12, 0));
        fs::copy(state.record(a), state.record(b)).unwrap();
        assert_eq!(load(&state.0, b, 96), legacy(96));
        for file in protected {
            assert_eq!(fs::read(file).unwrap(), b"24");
        }
    }

    #[test]
    fn interrupted_rotation_and_failed_retry_keep_the_last_committed_settings() {
        let state = State::new();
        let id = book();
        let path = state.record(id);
        let staged = path.with_extension("new");
        let backup = path.with_extension("bak");
        let previous = settings(1, 24, 12, 2);
        let next = settings(0, 24, 14, 0);
        save(&state.0, id, previous).unwrap();
        save(&state.0, id, next).unwrap();
        fs::rename(&path, &staged).unwrap(); // Interrupted before final rename.
        assert_eq!(load(&state.0, id, 24), previous);
        assert!(!path.exists() && staged.is_file() && backup.is_file());
        fs::write(&path, b"torn").unwrap();
        assert_eq!(load(&state.0, id, 24), previous);
        assert_eq!(load(&state.0, id, 25), legacy(25));
        assert_eq!(fs::read(&path).unwrap(), b"torn");
        fs::remove_file(&staged).unwrap();
        fs::create_dir(&staged).unwrap();
        assert!(save(&state.0, id, next).is_err());
        assert_eq!(load(&state.0, id, 24), previous);
        fs::remove_dir(&staged).unwrap();
        save(&state.0, id, next).unwrap();
        assert_eq!(load(&state.0, id, 24), next);
        for fields in [
            format!("1 {id} other 24 14 0"),
            format!("2 {id} serif 24 14 0"),
        ] {
            fs::write(&path, format!("{fields} {:08x}\n", checksum(&fields))).unwrap();
            assert_eq!(load(&state.0, id, 24), previous);
        }
    }

    #[test]
    fn rejects_unknown_faces_invalid_numbers_damage_and_large_input() {
        let state = State::new();
        let id = book();
        let path = state.record(id);
        for value in [settings(2, 24, 10, 0), settings(1, 0, 10, 1)] {
            assert_eq!(
                save(&state.0, id, value).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
        assert!(!path.parent().unwrap().exists());
        save(&state.0, id, settings(1, 24, 31, 7)).unwrap();
        let original = fs::read_to_string(&path).unwrap();
        fs::write(&path, original.replace("31", "32")).unwrap();
        assert_eq!(load(&state.0, id, 24), legacy(24));
        for tail in [
            "other 24 1 2",
            "1 24 1 2",
            "serif 0 1 2",
            "sans 65536 1 2",
            "sans 24 -1 2",
            "sans 24 1 +2",
            "sans 24 1 65536",
            "sans 24 1",
            "sans 24 1 2 3",
        ] {
            let fields = format!("1 {id} {tail}");
            let data = format!("{fields} {:08x}\n", checksum(&fields));
            assert!(decode(&data).is_none());
            fs::write(&path, data).unwrap();
            assert_eq!(load(&state.0, id, 24), legacy(24));
        }
        fs::write(&path, [0xff]).unwrap();
        assert_eq!(load(&state.0, id, 24), legacy(24));
        fs::write(&path, original).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(1 << 24)
            .unwrap();
        assert_eq!(load(&state.0, id, 24), legacy(24));
    }

    #[cfg(all(unix, not(target_os = "espidf")))]
    #[test]
    fn read_only_settings_still_load_and_links_cannot_redirect_writes() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let state = State::new();
        let id = book();
        let path = state.record(id);
        let dir = path.parent().unwrap();
        let previous = settings(1, 24, 11, 2);
        save(&state.0, id, previous).unwrap();
        let permissions = fs::metadata(dir).unwrap().permissions();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o555)).unwrap();
        let read = load(&state.0, id, 24);
        let write = save(&state.0, id, legacy(24));
        fs::set_permissions(dir, permissions).unwrap();
        assert_eq!(read, previous);
        assert_eq!(write.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        let outside = state.0.join("other");
        fs::rename(&path, &outside).unwrap();
        let original = fs::read(&outside).unwrap();
        for ext in ["txt", "bak", "new"] {
            let link = path.with_extension(ext);
            symlink(&outside, &link).unwrap();
            assert_eq!(load(&state.0, id, 24), legacy(24));
            assert!(save(&state.0, id, legacy(24)).is_err());
            fs::remove_file(link).unwrap();
        }
        fs::hard_link(&outside, path.with_extension("new")).unwrap();
        assert!(save(&state.0, id, legacy(24)).is_err());
        assert_eq!(fs::read(&outside).unwrap(), original);
        fs::remove_file(path.with_extension("new")).unwrap();
        fs::remove_dir(dir).unwrap();
        symlink(&state.0, dir).unwrap();
        assert!(save(&state.0, id, legacy(24)).is_err());
        assert!(!state.0.join(format!("{id}.txt")).exists());
    }
}
