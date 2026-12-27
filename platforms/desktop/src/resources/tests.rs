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
    };
    for (kind, n, limit) in [(Font, 32, 256 << 20), (Dictionary, 8, 512 << 20)] {
        let active: Vec<_> = (0..n).map(|_| item(true)).collect();
        assert!(kind.check_capacity(&active, None).is_err());
        let inactive: Vec<_> = (0..2 * n).map(|_| item(false)).collect();
        assert!(kind.check_capacity(&inactive, Some(1)).is_err());
        assert!(kind.check_capacity(&inactive[..1], Some(limit)).is_err());
    }
}
