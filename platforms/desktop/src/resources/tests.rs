use super::{Kind::*, *};
use crate::typography::{Overrides, Typography};
use sinopia_core::{
    Frame, TextReader,
    controls::{Change, Command::*, TypeCatalog},
};

#[test]
fn resources_live_aa_applies_the_private_copy_and_relaunch_restores_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let frame = Frame::new(480, 800, 384_000).unwrap();
    let load =
        || Typography::load(&frame, 24, Overrides::default(), Some(root.to_owned())).unwrap();
    fs::create_dir(root.join("fonts")).unwrap();
    fs::write(root.join("fonts/Legacy.ttf"), crate::DEFAULT_FONT).unwrap();
    let catalog = load();
    let (font, style) = catalog.layout();
    let mut screen =
        catalog.screen(TextReader::new("The tide clock", font, &frame, style).unwrap());
    let anchor = screen.anchor();
    let count = catalog.font_count();
    let path = root.join("Sans Reader.TTF");
    fs::write(&path, sinopia_fonts::SANS).unwrap();
    let name = install(root, Font, &path).unwrap();
    assert_eq!(name, "Sans Reader");
    assert_eq!(list(root, Font).unwrap(), [name.as_str()]);
    assert!(install(root, Font, &path).is_err());
    fs::remove_file(&path).unwrap();
    for command in [Menu, Down, Left, Down, Down, Down] {
        screen.handle(command, &frame).unwrap();
    }
    assert_eq!(screen.handle(Select, &frame), Ok(Change::Reflow));
    assert_eq!(screen.settings().font, count);
    assert_eq!(catalog.font_name(count), name);
    assert_eq!(screen.anchor(), anchor);
    assert_eq!(load().layout().0, sinopia_fonts::SANS);
    disable(root, Font, &name).unwrap();
    assert_eq!(disabled(root, Font).unwrap(), [name.as_str()]);
    assert_eq!(catalog.layout().0, sinopia_fonts::SANS);
    assert_eq!(load().layout().0, crate::DEFAULT_FONT);
    assert_eq!(load().font_count(), count);
    fs::write(&path, crate::DEFAULT_FONT).unwrap();
    assert!(install(root, Font, &path).is_err());
    enable(root, Font, &name).unwrap();
    assert_eq!(load().layout().0, sinopia_fonts::SANS);
    assert_eq!(catalog.font_count(), count + 1);
    disable(root, Font, &name).unwrap();
    let copy = inventory(root, Font).unwrap().pop().unwrap().path;
    fs::write(copy, b"no longer a font").unwrap();
    assert!(enable(root, Font, &name).is_err());
    assert_eq!(disabled(root, Font).unwrap(), [name.as_str()]);
}

#[test]
fn resources_reject_invalid_inputs_without_publishing_partial_copies() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for filename in ["broken.otf", "broken.ttc", ".hidden.ttf", "bad\nfont.ttf"] {
        let path = root.join(filename);
        fs::write(&path, b"invalid").unwrap();
        assert!(install(root, Font, &path).is_err());
    }
    #[cfg(unix)]
    {
        let link = root.join("link.ttf");
        std::os::unix::fs::symlink(root.join("broken.otf"), &link).unwrap();
        assert!(regular_size(&link, FONT_BYTES).is_err());
    }
    let path = root.join("huge.ttf");
    File::create(&path)
        .unwrap()
        .set_len(FONT_BYTES + 1)
        .unwrap();
    let usage = allocation_counter::measure(|| assert!(install(root, Font, &path).is_err()));
    assert!(usage.bytes_max < 128 * 1024);
    assert!(list(root, Font).unwrap().is_empty());
    assert!(disable(root, Font, "../../outside").is_err());
    let dir = directory(root, Font, false).unwrap();
    assert!(
        !fs::read_dir(dir)
            .unwrap()
            .any(|e| e.unwrap().file_type().unwrap().is_dir())
    );
}

#[test]
fn resources_bound_active_count_and_disabled_storage() {
    let item = |enabled| Item {
        name: String::new(),
        path: PathBuf::new(),
        enabled,
        bytes: 1,
        siblings: Vec::new(),
    };
    for (kind, n, limit) in [(Font, 32, 256 << 20), (Dictionary, 8, 512 << 20)] {
        let active: Vec<_> = (0..n).map(|_| item(true)).collect();
        assert!(kind.check_capacity(&active, None).is_err());
        let inactive: Vec<_> = (0..2 * n).map(|_| item(false)).collect();
        assert!(kind.check_capacity(&inactive, Some(1)).is_err());
        assert!(kind.check_capacity(&inactive[..1], Some(limit)).is_err());
    }
}

fn token(root: &Path, kind: Kind) -> String {
    menu(root, kind).unwrap().tokens.remove(0)
}

#[test]
fn remove_disabled_font_reclaims_space_and_leaves_the_source() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let source = root.join("Sail.ttf");
    fs::write(&source, sinopia_fonts::SANS).unwrap();
    install(root, Font, &source).unwrap();
    let active = token(root, Font);
    disable(root, Font, "Sail").unwrap();
    assert!(remove(root, Font, "Sail", &active).is_err());
    let off = token(root, Font);
    let lock = lock(&directory(root, Font, false).unwrap()).unwrap();
    assert!(remove(root, Font, "Sail", &off).is_err());
    drop(lock);
    remove(root, Font, "Sail", &off).unwrap();
    assert!(inventory(root, Font).unwrap().is_empty());
    assert_eq!(fs::read(&source).unwrap(), sinopia_fonts::SANS);
    assert!(!root.join("resources-v1/fonts/Sail.off").exists());
    install(root, Font, &source).unwrap();
    assert!(remove(root, Font, "Sail", &off).is_err());
    assert_eq!(paths(root, Font).len(), 1);
}

#[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
#[test]
fn replace_dictionary_under_its_original_name_and_leave_both_sources() {
    use sinopia_core::dictionary::StarDict;
    use sinopia_storage::FileReader;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let make = |dir: &str, definition: &[u8]| {
        let folder = root.join(dir);
        fs::create_dir(&folder).unwrap();
        let path = folder.join("Sea.ifo");
        let mut index = b"tide\0".to_vec();
        index.extend_from_slice(&0u32.to_be_bytes());
        index.extend_from_slice(&(definition.len() as u32).to_be_bytes());
        fs::write(&path, format!(
            "StarDict's dict ifo file\nversion=3.0.0\nbookname=Sea\nwordcount=1\nidxfilesize={}\nsametypesequence=m\n",index.len()
        )).unwrap();
        fs::write(path.with_extension("idx"), index).unwrap();
        fs::write(path.with_extension("dict"), definition).unwrap();
        path
    };
    let source = make("original", b"Sea level");
    let update = make("replacement", b"Changing water level");
    let bad = make("invalid", b"\xff");
    let name = install(root, Dictionary, &source).unwrap();
    let first = token(root, Dictionary);
    let private = paths(root, Dictionary).remove(0);
    let lookup = || {
        let read = |ext| FileReader::from(File::open(private.with_extension(ext)).unwrap());
        StarDict::open(read("ifo"), read("idx"), read("dict"))
            .unwrap()
            .lookup("tide")
            .unwrap()
            .unwrap()
    };
    assert!(replace(root, Dictionary, &name, &first, &bad).is_err());
    assert!(replace(root, Dictionary, &name, &first, &private).is_err());
    assert_eq!(lookup(), "Sea level");
    assert_eq!(token(root, Dictionary), first);
    replace(root, Dictionary, &name, &first, &update).unwrap();
    assert_eq!(lookup(), "Changing water level");
    assert!(remove(root, Dictionary, &name, &first).is_err());
    assert_eq!(paths(root, Dictionary), [private]);
    remove(root, Dictionary, &name, &token(root, Dictionary)).unwrap();
    assert!(paths(root, Dictionary).is_empty());
    assert_eq!(
        fs::read(source.with_extension("dict")).unwrap(),
        b"Sea level"
    );
    assert_eq!(
        fs::read(update.with_extension("dict")).unwrap(),
        b"Changing water level"
    );
}

#[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
#[test]
fn replacement_keeps_a_disabled_font_disabled_and_checks_capacity_after_subtraction() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let source = root.join("Sail.ttf");
    let replacement = root.join("Revised.otf");
    fs::write(&source, sinopia_fonts::SANS).unwrap();
    fs::write(&replacement, crate::DEFAULT_FONT).unwrap();
    install(root, Font, &source).unwrap();
    disable(root, Font, "Sail").unwrap();
    let off = token(root, Font);
    let dir = directory(root, Font, false).unwrap();
    // Saturate all 64 slots using sparse files, including 32 active
    // slots, while replacing the disabled item in place.
    for i in 0..63 {
        let state = if i < 32 { "on" } else { "off" };
        let folder = dir.join(format!("font{i}.{state}"));
        fs::create_dir(&folder).unwrap();
        File::create(folder.join(format!("font{i}.ttf")))
            .unwrap()
            .set_len(1)
            .unwrap();
    }
    assert!(install(root, Font, &replacement).is_err());
    replace(root, Font, "Sail", &off, &replacement).unwrap();
    assert!(disabled(root, Font).unwrap().contains(&"Sail".into()));
    assert_eq!(
        fs::read(dir.join("Sail.off/Sail.otf")).unwrap(),
        crate::DEFAULT_FONT
    );
    assert!(!dir.join("Sail.off/Sail.ttf").exists());
    assert_eq!(fs::read(source).unwrap(), sinopia_fonts::SANS);
    assert_eq!(fs::read(replacement).unwrap(), crate::DEFAULT_FONT);
}

#[cfg(unix)]
#[test]
fn do_not_delete_unexpected_files_or_links() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let source = root.join("Sail.ttf");
    fs::write(&source, sinopia_fonts::SANS).unwrap();
    install(root, Font, &source).unwrap();
    let private = paths(root, Font).remove(0);
    let unrelated = private.with_extension("notes");
    fs::write(&unrelated, b"keep").unwrap();
    assert!(remove(root, Font, "Sail", &token(root, Font)).is_err());
    assert_eq!(fs::read(&unrelated).unwrap(), b"keep");
    fs::remove_file(&unrelated).unwrap();
    fs::remove_file(&private).unwrap();
    fs::hard_link(&source, &private).unwrap();
    assert!(remove(root, Font, "Sail", &token(root, Font)).is_err());
    fs::remove_file(&private).unwrap();
    std::os::unix::fs::symlink(&source, &private).unwrap();
    assert!(remove(root, Font, "Sail", "stale").is_err());
    assert_eq!(fs::read(&source).unwrap(), sinopia_fonts::SANS);
}

#[test]
#[ignore = "requires extracted original GCIDE StarDict files"]
fn original_gcide_staged_reopened_and_removed() {
    use sinopia_core::dictionary::StarDict;
    use sinopia_storage::FileReader;
    let root = tempfile::tempdir().unwrap();
    let source = PathBuf::from(std::env::var_os("SINOPIA_GCIDE").unwrap()).join("stardict.ifo");
    let name = install(root.path(), Dictionary, &source).unwrap();
    let paths = paths(root.path(), Dictionary);
    let [path] = paths.as_slice() else {
        panic!("one GCIDE expected")
    };
    let read = |ext: &str| FileReader::from(File::open(path.with_extension(ext)).unwrap());
    let dict = StarDict::begin_open(read("ifo"), read("idx"), read("dict.dz"), 65536)
        .unwrap()
        .with_synonyms(read("syn"))
        .unwrap()
        .finish()
        .unwrap();
    assert!(
        dict.lookup("aardwolf")
            .unwrap()
            .unwrap()
            .contains("Aard-wolf")
    );
    let peak = allocation_counter::measure(|| {
        let entry = dict.lookup("unabased").unwrap().unwrap();
        assert_eq!(entry.len(), 29090);
        assert!(!entry.contains("<span"));
    });
    eprintln!(
        "Largest GCIDE entry additional Rust heap: {} bytes",
        peak.bytes_max
    );
    assert!(peak.bytes_max < 256 * 1024);
    drop(dict);
    remove(
        root.path(),
        Dictionary,
        &name,
        &token(root.path(), Dictionary),
    )
    .unwrap();
    assert!(!path.exists());
}
