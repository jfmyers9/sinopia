use super::super::{Catalog, installed, tests::Card};
use super::{InstallError::*, *};
use sinopia_core::controls::TypeCatalog;
use sinopia_fonts::{SANS, SERIF};

// Zero padding keeps the TrueType checksum intact but changes the face ID.
fn face(extra: usize) -> Vec<u8> {
    let mut bytes = SERIF.to_vec();
    bytes.resize(bytes.len() + extra, 0);
    bytes
}

#[test]
fn only_portable_single_component_names_pass() {
    for name in ["0.ttf", "A-z_9.TtF", "COM10.ttf", "Console.ttf"] {
        assert!(valid_filename(name), "{name}");
    }
    assert!(valid_filename(&format!("{}.ttf", "A".repeat(60))));
    assert!(!valid_filename(&format!("{}.ttf", "A".repeat(61))));
    for name in [
        "",
        ".ttf",
        "x",
        "x.otf",
        ".X.ttf",
        "-X.ttf",
        "_X.ttf",
        "X.ttf.",
        "X.ttf ",
        "X .ttf",
        "X.ttf.ttf",
        "A/B.ttf",
        "A\\B.ttf",
        "../x.ttf",
        "FOO~1.TTF",
        "A:B.ttf",
        "A\0.ttf",
        "é.ttf",
        "CON.ttf",
        "prn.ttf",
        "Aux.TTF",
        "nul.ttf",
        "com0.ttf",
        "Com9.ttf",
        "LpT1.ttf",
    ] {
        assert!(!valid_filename(name), "{name:?}");
    }
}

#[test]
fn invalid_uploads_and_builtins_do_not_touch_storage() {
    let card = Card::new();
    let put = |bytes: &[u8]| install(&card.0, "Face.ttf", bytes);
    assert_eq!(install(&card.0, "NUL.ttf", SERIF), Err(Name));
    assert_eq!(put(&[0; 11]), Err(Size));
    assert_eq!(put(&vec![0; MAX_FILE + 1]), Err(Size));
    assert_eq!(put(&[0; 12]), Err(Invalid));
    assert_eq!(put(&SERIF[..SERIF.len() / 2]), Err(Invalid));
    let mut damaged = face(4);
    damaged[50_000] ^= 1;
    assert_eq!(put(&damaged), Err(Invalid));
    assert_eq!(put(SERIF), Err(Exists));
    assert_eq!(put(SANS), Err(Exists));
    assert!(fs::read_dir(&card.0).unwrap().next().is_none());
}

#[test]
fn admission_reads_the_card_and_next_boot_sees_both_faces() {
    let card = Card::new();
    let root = card.0.join("Sinopia");
    let active = installed(&root, SERIF);
    let z = face(4);
    let a = face(8);
    install(&root, "Zulu.TTF", &z).unwrap();
    assert_eq!(install(&root, "zulu.ttf", &a), Err(Exists));
    assert_eq!(install(&root, "Copy.ttf", &z), Err(Exists));
    install(&root, "Alpha.ttf", &a).unwrap();
    assert_eq!(active.font_count(), 2);
    assert_eq!(fs::read_dir(root.join("Fonts")).unwrap().count(), 2);
    let next = Catalog::load(&root, SERIF);
    assert_eq!(next.font_count(), 4);
    assert_eq!(next.font_name(2), "Alpha");
    assert_eq!(next.font_name(3), "Zulu");
    assert!(next.font_bytes(2) == Some(&a[..]));
    assert!(next.font_bytes(3) == Some(&z[..]));
}

#[test]
fn admission_cannot_evict_an_existing_face_or_exceed_the_byte_limit() {
    let card = Card::new();
    for index in 1..=MAX_FACES {
        card.padded(&format!("Z{index}.ttf"), SERIF.len() + 4 * index);
    }
    assert_eq!(install(&card.0, "A.ttf", &face(32)), Err(Full));
    assert_eq!(Catalog::load(&card.0, SERIF).font_count(), MAX_FACES + 2);

    let card = Card::new();
    card.padded("Z.ttf", MAX_FILE);
    let room = MAX_TOTAL - MAX_FILE - SERIF.len();
    assert_eq!(install(&card.0, "A.ttf", &face(room + 1)), Err(Full));
    install(&card.0, "A.ttf", &face(room)).unwrap();
    let next = Catalog::load(&card.0, SERIF);
    assert_eq!(next.font_count(), 4);
    assert_eq!(next.font_bytes(3).unwrap().len(), MAX_FILE);
}

#[test]
fn reserve_a_boot_scan_entry_and_keep_interrupted_stages() {
    let card = Card::new();
    let dir = card.fonts();
    let old = dir.join("FONT0000.TMP");
    fs::write(&old, b"interrupted").unwrap();
    for i in 1..MAX_ENTRIES - 1 {
        File::create(dir.join(format!("{i}.txt"))).unwrap();
    }
    install(&card.0, "Added.ttf", &face(4)).unwrap();
    assert_eq!(Catalog::load(&card.0, SERIF).font_name(2), "Added");
    assert_eq!(install(&card.0, "Next.ttf", &face(8)), Err(Full));
    assert_eq!(fs::read(&old).unwrap(), b"interrupted");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), MAX_ENTRIES);
}

#[test]
fn alias_and_exhausted_staging_names_leave_the_card_intact() {
    let card = Card::new();
    let dir = card.fonts();
    fs::write(dir.join("Alias.ttf. "), b"old").unwrap();
    assert_eq!(install(&card.0, "ALIAS.ttf", &face(4)), Err(Exists));
    for i in 0..8 {
        fs::write(dir.join(format!("FONT{i:04}.TMP")), b"old").unwrap();
    }
    assert_eq!(install(&card.0, "Other.ttf", &face(4)), Err(Full));
    for entry in fs::read_dir(dir).unwrap() {
        assert_eq!(fs::read(entry.unwrap().path()).unwrap(), b"old");
    }
}

#[test]
fn rejected_readback_cleans_its_stage_and_never_publishes() {
    let card = Card::new();
    let dir = card.fonts();
    let dest = dir.join("Face.ttf");
    let expected = [7; 1025];
    for len in [1024, 1025, 1026] {
        let (pending, mut file) = Pending::create(&dir).unwrap();
        let mut staged = vec![7; len];
        if len == expected.len() {
            staged[1024] ^= 1;
        }
        file.write_all(&staged).unwrap();
        drop(file);
        assert_eq!(pending.publish(&dest, &expected), Err(Storage));
        assert!(fs::read_dir(&dir).unwrap().next().is_none());
    }
}

#[test]
fn both_publication_paths_refuse_a_late_collision() {
    let card = Card::new();
    let dir = card.fonts();
    let dest = dir.join("Face.ttf");
    let (pending, mut file) = Pending::create(&dir).unwrap();
    file.write_all(b"new").unwrap();
    drop(file);
    fs::write(&dest, b"old").unwrap();
    assert_eq!(pending.rename_on_fat(&dest), Err(Exists));
    assert_eq!(pending.publish(&dest, b"new"), Err(Exists));
    assert_eq!(fs::read(&dest).unwrap(), b"old");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    let (pending, mut file) = Pending::create(&dir).unwrap();
    file.write_all(b"new").unwrap();
    drop(file);
    let other = dir.join("Other.ttf");
    pending.rename_on_fat(&other).unwrap();
    drop(pending);
    assert_eq!(fs::read(other).unwrap(), b"new");
}

#[cfg(unix)]
#[test]
fn refuse_linked_directories_and_fonts_and_never_follow_a_staging_link() {
    use std::os::unix::fs::symlink;
    let card = Card::new();
    let outside = Card::new();
    let bytes = face(4);
    for root in [card.0.join("Sinopia"), card.0.join("Fonts")] {
        symlink(&outside.0, &root).unwrap();
    }
    for root in [&card.0.join("Sinopia"), &card.0] {
        assert_eq!(install(root, "Face.ttf", &bytes), Err(Storage));
    }
    assert!(fs::read_dir(&outside.0).unwrap().next().is_none());

    let card = Card::new();
    let dir = card.fonts();
    let target = outside.0.join("unrelated");
    fs::write(&target, b"unrelated").unwrap();
    symlink(&target, dir.join("FONT0000.TMP")).unwrap();
    install(&card.0, "Good.ttf", &bytes).unwrap();
    symlink(&target, dir.join("Link.ttf")).unwrap();
    assert_eq!(install(&card.0, "Link.ttf", &face(8)), Err(Exists));
    assert_eq!(install(&card.0, "Next.ttf", &face(8)), Err(Storage));
    assert_eq!(fs::read(target).unwrap(), b"unrelated");
}
