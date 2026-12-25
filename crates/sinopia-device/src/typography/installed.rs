//! Immutable font bytes live for the boot, so changing chapters or books
//! neither reopens the card nor copies the active font.
use super::{Fonts, Frame, TextReader, TextStyle, TypeCatalog, TypeSettings};
use sinopia_core::{FrameError, PixelFormat};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    ptr,
    sync::OnceLock,
};

mod install;
pub use install::{InstallError, install, valid_filename};

const MAX_FACES: usize = 4;
const MAX_FILE: usize = 1536 * 1024;
const MAX_TOTAL: usize = 2 * 1024 * 1024;
// Allow some damaged or duplicate files without a long boot-time scan.
const MAX_READ: usize = 2 * MAX_TOTAL;
const MAX_ENTRIES: usize = 128;
const MAX_CANDIDATES: usize = 12;

// The board mounts one card. Host replays can open several independent
// virtual cards in a process. Never serve one card's files to another.
const ROOTS: usize = if cfg!(target_os = "espidf") { 1 } else { 16 };
static BOOTS: [OnceLock<Catalog>; ROOTS] = [const { OnceLock::new() }; ROOTS];

struct Face {
    name: String,
    bytes: Vec<u8>,
    id: u64,
}

struct Catalog {
    root: PathBuf,
    builtins: Fonts<'static>,
    primary_id: OnceLock<u64>,
    faces: Vec<Face>,
}

/// Scan the trusted Sinopia state root's Fonts directory once. Reboot to
/// pick up card changes. Among the first 128 entries, try at most 12 TTF
/// files in filename order, reading up to 4 MiB. Retain at most four
/// faces (1.5 MiB each, 2 MiB combined). Missing fonts leave both built-ins.
/// Firmware caches one root. Host simulations cache up to 16 distinct
/// root/primary pairs before falling back to built-ins.
pub fn installed(root: &Path, primary: &'static [u8]) -> &'static dyn TypeCatalog {
    static DEFAULT: Fonts<'static> = Fonts(sinopia_fonts::SERIF);
    let mut fallback = &DEFAULT;
    for slot in &BOOTS {
        let catalog = slot.get_or_init(|| Catalog::load(root, primary));
        if ptr::eq(catalog.builtins.0, primary) {
            if catalog.root == root {
                return catalog;
            }
            fallback = &catalog.builtins;
        }
    }
    fallback
}

// FNV-1a over the complete file. A local preference key, not an integrity check.
fn identity(bytes: &[u8]) -> u64 {
    update_id(0xcbf29ce484222325, bytes)
}

fn update_id(seed: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(seed, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    })
}

/// Stable across renames and slot changes. Match only immutable cached slices
/// by address, so a short-lived, unrelated catalog cannot reuse a stale ID.
pub fn face_id(catalog: &dyn TypeCatalog, index: usize) -> Option<u64> {
    static SERIF: OnceLock<u64> = OnceLock::new();
    static SANS: OnceLock<u64> = OnceLock::new();
    let bytes = catalog.font_bytes(index)?;
    for (font, id) in [(sinopia_fonts::SERIF, &SERIF), (sinopia_fonts::SANS, &SANS)] {
        if ptr::eq(bytes, font) {
            return Some(*id.get_or_init(|| identity(bytes)));
        }
    }
    for boot in BOOTS.iter().filter_map(OnceLock::get) {
        if ptr::eq(bytes, boot.builtins.0) {
            return Some(*boot.primary_id.get_or_init(|| identity(bytes)));
        }
        if let Some(face) = boot
            .faces
            .iter()
            .find(|face| ptr::eq(bytes, face.bytes.as_slice()))
        {
            return Some(face.id);
        }
    }
    Some(identity(bytes))
}

impl TypeCatalog for Catalog {
    fn font_count(&self) -> usize {
        self.builtins.font_count() + self.faces.len()
    }

    fn font_name(&self, index: usize) -> &str {
        match index.checked_sub(self.builtins.font_count()) {
            Some(i) => self.faces.get(i).map_or("", |face| &face.name),
            None => self.builtins.font_name(index),
        }
    }

    fn font_bytes(&self, index: usize) -> Option<&[u8]> {
        match index.checked_sub(self.builtins.font_count()) {
            Some(i) => Some(&self.faces.get(i)?.bytes),
            None => self.builtins.font_bytes(index),
        }
    }

    fn resized(&self, style: TextStyle, font_size: u16) -> TextStyle {
        self.builtins.resized(style, font_size)
    }

    fn applied(&self, _: TypeSettings) {}
}

impl Catalog {
    fn load(root: &Path, primary: &'static [u8]) -> Self {
        let mut catalog = Self {
            root: root.to_owned(),
            builtins: Fonts(primary),
            primary_id: OnceLock::new(),
            faces: Vec::new(),
        };
        let dir = root.join("Fonts");
        let names = candidates(&dir);
        if names.is_empty() || catalog.faces.try_reserve_exact(MAX_FACES).is_err() {
            return catalog;
        }
        let mut remaining = MAX_TOTAL;
        let mut read_budget = MAX_READ;
        for mut name in names {
            let Some(bytes) = read_face(&dir.join(&name), remaining, &mut read_budget) else {
                continue;
            };
            let id = identity(&bytes);
            if catalog.faces.iter().any(|face| face.id == id) {
                continue;
            }
            name.truncate(name.len() - ".ttf".len());
            remaining -= bytes.len();
            catalog.faces.push(Face { name, bytes, id });
            if catalog.faces.len() == MAX_FACES || remaining == 0 {
                break;
            }
        }
        catalog
    }
}

fn candidate(name: &str) -> bool {
    name.len() <= 128
        && !name.starts_with('.')
        && !name.chars().any(char::is_control)
        && Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ttf"))
}

// Bound directory work and close the iterator before opening any font.
// Take the alphabetically first candidates within the scan window.
fn candidates(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    #[cfg(not(target_os = "espidf"))]
    if !dir.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return names;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return names;
    };
    if names.try_reserve_exact(MAX_CANDIDATES).is_err() {
        return names;
    }
    for entry in entries.take(MAX_ENTRIES).flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !candidate(&name) || !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let i = names.partition_point(|n| n < &name);
        if i < MAX_CANDIDATES {
            if names.len() == MAX_CANDIDATES {
                names.pop();
            }
            names.insert(i, name);
        }
    }
    names
}

fn read_face(path: &Path, remaining: usize, read_budget: &mut usize) -> Option<Vec<u8>> {
    let mut file = File::open(path).ok()?;
    let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
    if !(12..=MAX_FILE.min(remaining).min(*read_budget)).contains(&len) {
        return None;
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).ok()?;
    bytes.resize(len, 0);
    *read_budget -= len;
    file.read_exact(&mut bytes).ok()?;
    if file.read(&mut [0]).ok()? != 0 {
        return None;
    }
    validate(&bytes).ok()?;
    Some(bytes)
}

fn validate(bytes: &[u8]) -> Result<(), InstallError> {
    if !true_type(bytes) {
        return Err(InstallError::Invalid);
    }
    // Use the reader's actual font parser and metrics before exposing a face.
    let frame =
        Frame::with_format(96, 64, PixelFormat::Mono1, 768).map_err(|error| match error {
            FrameError::AllocationFailed => InstallError::Memory,
            _ => InstallError::Invalid,
        })?;
    TextReader::new("Aa", bytes, &frame, TextStyle::new(16)).map_err(|_| InstallError::Invalid)?;
    Ok(())
}

// The metrics parser alone accepts fonts whose outlines were truncated.
// Require a standalone TrueType directory and complete outline tables.
fn true_type(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || !matches!(&bytes[..4], b"\0\x01\0\0" | b"true") {
        return false;
    }
    let count = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
    let end = 12 + 16 * count;
    let Some(directory) = bytes.get(12..end) else {
        return false;
    };
    let tables = directory.as_chunks::<16>().0;
    for table in tables {
        let offset = u32::from_be_bytes(table[8..12].try_into().unwrap()) as usize;
        let len = u32::from_be_bytes(table[12..16].try_into().unwrap()) as usize;
        if offset < end || offset > bytes.len() || len > bytes.len() - offset {
            return false;
        }
        // The renderer collects these two subtable lists into memory.
        // Reject inflated counts before asking it to parse the file.
        let data = &bytes[offset..offset + len];
        match &table[..4] {
            b"cmap" | b"kern" if data.len() < 4 => return false,
            b"kern" if data[..2] != [0, 0] => {
                // Apple kern uses a 32-bit count after its fixed-point version.
                if len < 8 || u32::from_be_bytes(data[4..8].try_into().unwrap()) > 32 {
                    return false;
                }
            }
            b"cmap" | b"kern" => {
                let count = usize::from(u16::from_be_bytes([data[2], data[3]]));
                if count > 32 || (&table[..4] == b"cmap" && (count == 0 || len < 4 + 8 * count)) {
                    return false;
                }
            }
            _ => {}
        }
    }
    [b"cmap", b"glyf", b"hmtx", b"loca"].iter().all(|tag| {
        tables
            .iter()
            .any(|table| table[..4] == **tag && table[12..] != [0; 4])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::View;
    use sinopia_fonts::{SANS, SERIF};
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub(super) struct Card(pub(super) PathBuf);

    impl Card {
        pub(super) fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "sinopia-fonts-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }

        pub(super) fn fonts(&self) -> PathBuf {
            let dir = self.0.join("Fonts");
            fs::create_dir_all(&dir).unwrap();
            dir
        }

        pub(super) fn padded(&self, name: &str, size: usize) {
            use std::io::Write;
            let mut file = File::create(self.fonts().join(name)).unwrap();
            file.write_all(SERIF).unwrap();
            file.set_len(size as u64).unwrap();
        }
    }

    impl Drop for Card {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn persisted_id_uses_the_same_bytes_on_every_platform() {
        assert_eq!(face_id(&Fonts(b"hello"), 0), Some(0xa430d84680aabd0b));
    }

    #[test]
    fn missing_directory_is_read_only_and_keeps_host_primary() {
        let card = Card::new();
        let primary =
            include_bytes!("../../../sinopia-core/tests/fixtures/LiberationSerif-Regular.ttf");
        let fonts = installed(&card.0, primary);
        assert_eq!(fonts.font_count(), 2);
        assert!(ptr::eq(fonts.font_bytes(0).unwrap(), primary.as_slice()));
        assert_eq!(fonts.font_name(0), "Liberation Serif");
        assert_eq!(fonts.font_name(1), "Liberation Sans");
        assert_eq!(fonts.font_bytes(1), Some(SANS));
        assert_eq!(fonts.font_name(2), "");
        assert_eq!(face_id(fonts, usize::MAX), None);
        assert_eq!(fonts.resized(TextStyle::new(20), 28), TextStyle::new(28));
        assert!(!card.0.join("Fonts").exists());
    }

    #[test]
    fn cards_are_isolated_and_renaming_moves_the_slot_but_not_the_id() {
        let first = Card::new();
        let dir = first.fonts();
        fs::write(dir.join("Zulu.TTF"), SERIF).unwrap();
        fs::write(dir.join("A Reader.ttf"), SANS).unwrap();
        fs::write(dir.join("Duplicate.ttf"), SANS).unwrap();
        let fonts = installed(&first.0, SERIF);
        assert_eq!(fonts.font_count(), 4);
        assert_eq!(fonts.font_name(2), "A Reader");
        assert_eq!(fonts.font_name(3), "Zulu");
        assert_eq!(face_id(fonts, 2), face_id(&Fonts(SERIF), 1));
        assert_ne!(face_id(fonts, 2), face_id(fonts, 3));
        let bytes = fonts.font_bytes(3).unwrap();
        fs::remove_dir_all(dir).unwrap();
        let again = installed(&first.0, SERIF);
        assert!(ptr::eq(bytes, again.font_bytes(3).unwrap()));
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        TextReader::new("Reading", bytes, &frame, TextStyle::new(24))
            .unwrap()
            .render(&mut frame);
        assert!(frame.pixels().iter().any(|&byte| byte != 255));

        let second = Card::new();
        fs::write(second.fonts().join("A Reader.ttf"), SERIF).unwrap();
        let changed = installed(&second.0, SERIF);
        assert_eq!(changed.font_count(), 3);
        assert_eq!(face_id(changed, 2), face_id(fonts, 3));
        assert_ne!(face_id(changed, 2), face_id(fonts, 2));
        assert_eq!(fonts.font_name(3), "Zulu");
    }

    #[test]
    fn invalid_fonts_and_non_files_are_skipped_before_a_valid_face() {
        let card = Card::new();
        let dir = card.fonts();
        fs::write(dir.join("Bad.ttf"), b"not a TTF").unwrap();
        fs::write(dir.join("Cut.ttf"), &SERIF[..SERIF.len() - 10]).unwrap();
        let mut bad_offset = SERIF.to_vec();
        bad_offset[20..24].fill(255);
        fs::write(dir.join("Offset.ttf"), bad_offset).unwrap();
        let mut bad_counts = SERIF.to_vec();
        let table = SERIF[12..]
            .as_chunks::<16>()
            .0
            .iter()
            .find(|t| &t[..4] == b"cmap")
            .unwrap();
        let offset = u32::from_be_bytes(table[8..12].try_into().unwrap()) as usize;
        bad_counts[offset + 2..offset + 4].fill(255);
        fs::write(dir.join("Counts.ttf"), bad_counts).unwrap();
        fs::write(dir.join(".hidden.ttf"), SERIF).unwrap();
        fs::write(dir.join("Other.otf"), SERIF).unwrap();
        fs::create_dir(dir.join("Folder.ttf")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join(".hidden.ttf"), dir.join("Link.ttf")).unwrap();
        fs::write(dir.join("Valid.ttf"), SANS).unwrap();
        let fonts = Catalog::load(&card.0, SERIF);
        assert_eq!(fonts.font_count(), 3);
        assert_eq!(fonts.font_name(2), "Valid");
        assert_eq!(fonts.font_bytes(2), Some(SANS));
    }

    #[test]
    fn failed_validation_counts_against_the_boot_read_budget() {
        let card = Card::new();
        let dir = card.fonts();
        let bad = dir.join("corrupt.ttf");
        fs::write(&bad, [0; 128]).unwrap();
        let valid = dir.join("valid.ttf");
        fs::write(&valid, SERIF).unwrap();
        let mut budget = SERIF.len();
        assert!(read_face(&bad, MAX_TOTAL, &mut budget).is_none());
        assert!(read_face(&valid, MAX_TOTAL, &mut budget).is_none());
        assert_eq!(budget, SERIF.len() - 128);
    }

    #[test]
    fn per_file_and_resident_limits_skip_oversize_and_allow_an_exact_fit() {
        let card = Card::new();
        card.padded("A.ttf", MAX_FILE + 1);
        card.padded("B.ttf", MAX_FILE);
        card.padded("C.ttf", MAX_TOTAL - MAX_FILE + 1);
        card.padded("D.ttf", MAX_TOTAL - MAX_FILE);
        let fonts = Catalog::load(&card.0, SERIF);
        assert_eq!(fonts.font_count(), 4);
        assert_eq!(fonts.font_name(2), "B");
        assert_eq!(fonts.font_name(3), "D");
        assert_eq!(
            fonts.faces.iter().map(|f| f.bytes.len()).sum::<usize>(),
            MAX_TOTAL
        );
        assert_ne!(face_id(&fonts, 2), face_id(&fonts, 3));
    }

    #[test]
    fn selection_and_retained_faces_are_bounded_in_filename_order() {
        let card = Card::new();
        for i in (0..MAX_CANDIDATES + 2).rev() {
            card.padded(&format!("Face{i:02}.ttf"), SERIF.len() + i * 4);
        }
        assert_eq!(candidates(&card.fonts()).len(), MAX_CANDIDATES);
        let fonts = Catalog::load(&card.0, SERIF);
        assert_eq!(fonts.font_count(), 2 + MAX_FACES);
        assert_eq!(fonts.font_name(2), "Face00");
        assert_eq!(fonts.font_name(5), "Face03");
    }
}
