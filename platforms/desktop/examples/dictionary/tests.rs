use super::*;
use std::{fs, path::PathBuf};
use tempfile::{TempDir, tempdir};

struct Fixture {
    _root: TempDir,
    ifo: PathBuf,
    state: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempdir().unwrap();
        let ifo = root.path().join("Sea words.v1.ifo");
        let state = root.path().join("card");
        fs::create_dir(&state).unwrap();
        let mut index = Vec::new();
        let mut data = Vec::new();
        for (word, definition) in [
            ("sea", "Salt water."),
            ("tide", "Rise and fall.\n\x1b[31m"),
            ("école", "Une école."),
        ] {
            index.extend_from_slice(word.as_bytes());
            index.push(0);
            index.extend_from_slice(&(data.len() as u32).to_be_bytes());
            index.extend_from_slice(&(definition.len() as u32).to_be_bytes());
            data.extend_from_slice(definition.as_bytes());
        }
        fs::write(&ifo, format!(
            "StarDict's dict ifo file\nversion=3.0.0\nbookname=Sea\nwordcount=3\nidxfilesize={}\nsametypesequence=m\n",
            index.len()
        )).unwrap();
        fs::write(ifo.with_extension("idx"), index).unwrap();
        fs::write(ifo.with_extension("dict"), data).unwrap();
        Self {
            _root: root,
            ifo,
            state,
        }
    }

    fn check(&self) -> Result<Option<String>> {
        run(&["check".into(), self.ifo.clone().into()])
    }

    fn lookup(&self, word: &str) -> Result<Option<String>> {
        run(&["lookup".into(), self.ifo.clone().into(), word.into()])
    }

    fn install(&self, slot: &str) -> Result<Option<String>> {
        run(&[
            "install".into(),
            self.ifo.clone().into(),
            self.state.clone().into(),
            slot.into(),
        ])
    }

    fn empty(&self) -> bool {
        fs::read_dir(&self.state).unwrap().next().is_none()
    }
}

#[test]
fn check_lookup_and_miss_use_shared_reader() {
    let f = Fixture::new();
    assert_eq!(
        f.check().unwrap().unwrap(),
        "OK. Checked file sizes, metadata and 3 index entries. Definitions are checked on lookup."
    );
    assert_eq!(f.lookup("SEA").unwrap().as_deref(), Some("Salt water."));
    assert_eq!(f.lookup("école").unwrap().as_deref(), Some("Une école."));
    assert_eq!(
        f.lookup("tide").unwrap().as_deref(),
        Some("Rise and fall.\n�[31m")
    );
    assert_eq!(f.lookup("clock").unwrap(), None);
    assert!(f.empty());
}

#[test]
fn only_lookup_validates_a_definition() {
    let f = Fixture::new();
    fs::write(f.ifo.with_extension("dict"), "Salt water.").unwrap();
    f.check().unwrap();
    assert!(f.lookup("sea").unwrap().is_some());
    assert_eq!(
        f.lookup("tide").unwrap_err().to_string(),
        "Damaged dictionary entry."
    );
}

#[test]
fn usage_bad_paths_and_slot_numbers_never_install() {
    let mut f = Fixture::new();
    assert!(run(&[]).is_err());
    assert!(run(&["--help".into()]).unwrap().unwrap().contains("lookup"));
    assert!(run(&["lookup".into(), f.ifo.clone().into()]).is_err());
    assert!(f.lookup("   ").is_err());
    assert!(run(&["check".into(), f.ifo.with_extension("idx").into()]).is_err());
    for invalid in ["0", "5", "01", "-1", "+3", "../2"] {
        assert!(f.install(invalid).is_err());
    }
    assert!(f.empty());
    fs::remove_dir(&f.state).unwrap();
    assert!(f.install("1").is_err());
    assert!(!f.state.exists());
    f.state = f.ifo.clone();
    assert!(f.install("1").is_err());
}

#[test]
fn missing_invalid_or_oversized_inputs_do_not_publish() {
    for (ext, limit) in [
        ("ifo", MAX_METADATA),
        ("idx", MAX_INDEX),
        ("dict", MAX_DATA),
    ] {
        let f = Fixture::new();
        let path = f.ifo.with_extension(ext);
        File::create(&path).unwrap().set_len(limit + 1).unwrap();
        assert!(
            f.check()
                .unwrap_err()
                .to_string()
                .contains(&limit.to_string())
        );
        assert!(f.install("1").is_err());
        fs::write(&path, []).unwrap();
        assert!(f.install("1").is_err());
        fs::remove_file(&path).unwrap();
        assert!(f.install("1").is_err());
        assert!(f.empty());
    }
    let f = Fixture::new();
    let idx = f.ifo.with_extension("idx");
    let mut bytes = fs::read(&idx).unwrap();
    bytes[0] = b'z'; // declared index length matches but order is invalid
    fs::write(idx, bytes).unwrap();
    assert!(f.install("1").is_err());
    assert!(f.empty());
}

#[test]
fn all_slots_preserve_exact_bytes_and_reopen() {
    let f = Fixture::new();
    let data = f.ifo.with_extension("dict");
    let mut file = File::options().append(true).open(&data).unwrap();
    file.write_all(&[0xab; 65537]).unwrap();
    drop(file);
    for (slot, base) in [
        ("1", "dictionary"),
        ("2", "dictionary2"),
        ("3", "dictionary3"),
        ("4", "dictionary4"),
    ] {
        assert_eq!(
            f.install(slot).unwrap().unwrap(),
            format!("Installed and verified {base}.ifo, {base}.idx and {base}.dict.")
        );
        assert!(f.install(slot).is_err());
        let installed = f.state.join(format!("{base}.ifo"));
        for ext in ["ifo", "idx", "dict"] {
            assert_eq!(
                fs::read(installed.with_extension(ext)).unwrap(),
                fs::read(f.ifo.with_extension(ext)).unwrap()
            );
        }
        assert_eq!(
            run(&["lookup".into(), installed.into(), "sea".into()])
                .unwrap()
                .as_deref(),
            Some("Salt water.")
        );
    }
    assert_eq!(fs::read_dir(&f.state).unwrap().count(), 12);
}

#[test]
fn install_heap_stays_bounded_with_large_data() {
    let f = Fixture::new();
    File::options()
        .write(true)
        .open(f.ifo.with_extension("dict"))
        .unwrap()
        .set_len(4 << 20)
        .unwrap();
    // Excludes fixture setup, the two 16 KiB stack buffers and OS caching.
    let measured = allocation_counter::measure(|| {
        f.install("1").unwrap();
    });
    assert!(measured.bytes_max < 64 * 1024);
    assert_eq!(
        fs::metadata(f.state.join("dictionary.dict")).unwrap().len(),
        4 << 20
    );
}

#[test]
fn partial_slots_are_preserved_even_without_metadata() {
    let f = Fixture::new();
    for ext in ["ifo", "idx", "dict"] {
        let conflict = f.state.join(format!("dictionary3.{ext}"));
        fs::write(&conflict, "keep").unwrap();
        assert!(f.install("3").is_err());
        assert_eq!(fs::read(&conflict).unwrap(), b"keep");
        fs::remove_file(conflict).unwrap();
        assert!(f.empty());
    }
}

#[cfg(unix)]
#[test]
fn dangling_and_live_links_are_conflicts() {
    use std::os::unix::fs::symlink;
    let mut f = Fixture::new();
    let missing = f.state.join("missing");
    for (name, target) in [("dictionary.ifo", &missing), ("dictionary.idx", &f.ifo)] {
        let link = f.state.join(name);
        symlink(target, &link).unwrap();
        assert!(f.install("1").is_err());
        assert_eq!(link.read_link().unwrap(), *target);
        fs::remove_file(link).unwrap();
        assert!(f.empty());
    }
    let alias = f.ifo.with_file_name("alias");
    symlink(&f.state, &alias).unwrap();
    f.state = alias;
    assert!(f.install("2").is_err());
    assert!(f.empty());
    let data = f.ifo.with_extension("dict");
    fs::remove_file(&data).unwrap();
    symlink(&f.ifo, data).unwrap();
    assert!(f.check().is_err());
}

#[test]
fn failed_last_copy_removes_only_our_partial_files() {
    let f = Fixture::new();
    let set = Set::open(&f.ifo).unwrap();
    set.validate().unwrap();
    let other = f.state.join("dictionary2.dict");
    fs::write(&other, "keep").unwrap();
    fs::write(&f.ifo, "truncated").unwrap();
    assert!(install::copy(&set, &f.state, "dictionary").is_err());
    assert_eq!(fs::read(&other).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&f.state).unwrap().count(), 1);
}

#[test]
fn unpublished_sidecars_reserve_the_slot_and_ambiguous_sets_are_rejected() {
    for ext in ["syn", "dict.dz"] {
        let f = Fixture::new();
        let sibling = f.state.join(format!("dictionary.{ext}"));
        fs::write(&sibling, "other data").unwrap();
        assert!(f.install("1").is_err());
        assert_eq!(fs::read_to_string(&sibling).unwrap(), "other data");
        assert_eq!(fs::read_dir(&f.state).unwrap().count(), 1);
    }
    let f = Fixture::new();
    fs::write(f.ifo.with_extension("dict.dz"), "other data").unwrap();
    assert!(f.install("1").is_err());
    assert!(f.empty());
}

/// End-to-end regression using a locally supplied archive, never downloaded
/// or embedded. Duplicate keys and aliases can legitimately share a result.
#[test]
#[ignore = "requires original extracted GCIDE files and release optimization"]
fn all_gcide_headwords_and_aliases_after_restore() {
    use std::io::{BufRead, BufReader, Read};
    let root = PathBuf::from(std::env::var_os("SINOPIA_GCIDE").unwrap());
    let set = Set::open(&root.join("stardict.ifo")).unwrap();
    let (rows, dict) = set.validate().unwrap();
    let cache = dict.checkpoints().unwrap();
    drop(dict);
    let dict = StarDict::begin_open(
        set.ifo.reader().unwrap(),
        set.index.reader().unwrap(),
        set.data.reader().unwrap(),
        OPEN_HEAP,
    )
    .unwrap()
    .with_synonyms(set.syn.as_ref().unwrap().reader().unwrap())
    .unwrap()
    .restore(&cache)
    .unwrap();
    assert_eq!(rows, 119_587);
    for (ext, size, expected) in [("idx", 8, 108_121), ("syn", 4, 11_466)] {
        let mut input = BufReader::new(File::open(root.join(format!("stardict.{ext}"))).unwrap());
        let mut word = Vec::new();
        let mut count = 0;
        while input.read_until(0, &mut word).unwrap() != 0 {
            assert_eq!(word.pop(), Some(0));
            let name = std::str::from_utf8(&word).unwrap();
            assert!(dict.lookup(name).unwrap().is_some(), "missing {name}");
            input.read_exact(&mut [0; 8][..size]).unwrap();
            count += 1;
            word.clear();
        }
        assert_eq!(count, expected);
        eprintln!(
            "GCIDE {ext}: {count} rows resolved with {} bytes of checkpoints",
            cache.len()
        );
    }
}
