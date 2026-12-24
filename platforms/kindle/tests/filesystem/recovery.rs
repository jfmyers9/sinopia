use super::*;
use sinopia_kindle::{PW5, PW6};

// Preserve the ZIP directory (and therefore BookId), but break the payload
// of the first stored XHTML entry. Discovery alone cannot detect this.
fn damaged() -> Vec<u8> {
    let mut data = EPUB.to_vec();
    let start = b"<h1>The Harbour Bell";
    let offset = data.windows(start.len()).position(|s| s == start).unwrap();
    data[offset] = 0xff;
    data
}

#[test]
fn retry_only_matching_copies_before_presenting_the_restored_passage() {
    for profile in [PW5, PW6] {
        let dir = Directory::new();
        for name in ["a.epub", "b.epub"] {
            fs::write(dir.0.join(name), EPUB).unwrap();
        }
        let mut library = dir.open();
        let row = library.shelf().selected().unwrap();
        let id = row.id.unwrap();
        let bad = row.locations[0].clone();
        let good = row.locations[1].clone();
        fs::write(&bad, damaged()).unwrap();
        let state = dir.state();
        let anchor = ReadingPosition {
            chapter: Some(0),
            byte_offset: 54,
        };
        let mut store = FileHost::new(&state);
        store.save(id, anchor).unwrap();
        let limits = Limits {
            frame_bytes: usize::from(profile.width).div_ceil(8) * usize::from(profile.height),
            ..Limits::embedded()
        };

        // Direct open must report the broken target without using its sibling.
        let direct = |path: &PathBuf| Library::open_book(&dir.0, &state, path).unwrap();
        let mut panel = Panel::default();
        let mut keys = [Right].into_iter();
        assert!(
            direct(&bad)
                .run(profile, FONT, &limits, &mut panel, &mut keys)
                .is_err()
        );
        assert_eq!(keys.next(), Some(Right));
        assert!(panel.frames.is_empty());

        // A rejected refresh of the recovered page stops the session.
        let trace = observe(&mut library);
        panel.fail_at = 2;
        let mut keys = [Select, Right].into_iter();
        assert!(matches!(
            library.run(profile, FONT, &limits, &mut panel, &mut keys),
            Err(Error::Display(_))
        ));
        assert_eq!(keys.next(), Some(Right));
        assert!(trace.borrow().is_empty());
        assert!(!state.join("recent.ids").exists());
        assert_eq!(store.load(id).unwrap(), Some(anchor));

        let mut recovered = Panel::default();
        assert_eq!(
            library
                .run(profile, FONT, &limits, &mut recovered, [Select])
                .unwrap(),
            Some(anchor)
        );
        assert_eq!(
            *trace.borrow(),
            [(id, anchor, Cause::Open), (id, anchor, Cause::Close)]
        );
        let mut reference = Panel::default();
        direct(&good)
            .run(profile, FONT, &limits, &mut reference, [])
            .unwrap();
        assert_eq!(recovered.frames.len(), 2);
        assert!(recovered.frames[1] == reference.frames[0]);

        // No copy has a readable saved chapter. Keep the shelf responsive
        // and the save intact until the user can replace the files.
        fs::write(&good, damaged()).unwrap();
        let mut reboot = dir.open();
        let trace = observe(&mut reboot);
        let mut panel = Panel::default();
        let mut keys = [Select, Back, Right].into_iter();
        assert_eq!(
            reboot
                .run(profile, FONT, &limits, &mut panel, &mut keys)
                .unwrap(),
            None
        );
        assert_eq!(keys.next(), Some(Right));
        assert_eq!(panel.frames.len(), 2);
        assert!(trace.borrow().is_empty());
        assert_eq!(store.load(id).unwrap(), Some(anchor));
    }
}

#[test]
fn stale_or_torn_positions_never_adopt_a_backup_or_a_later_chapter() {
    let dir = Directory::new();
    fs::write(dir.0.join("book.epub"), EPUB).unwrap();
    let id = dir.open().shelf().selected().unwrap().id.unwrap();
    let mut reference = Panel::default();
    let first = dir
        .open()
        .run(PROFILE, FONT, &Limits::embedded(), &mut reference, [Select])
        .unwrap();
    let path = dir.state().join(format!("{id}.position"));
    fs::write(path.with_extension("bak"), b"2:2:0").unwrap();
    fs::write(path.with_extension("1.0.tmp"), b"2:1:439").unwrap();
    // Byte 17 falls inside the first curly quotation mark in chapter 1.
    for record in ["2:1:17", "2:9:5", "2:1:"] {
        fs::write(&path, record).unwrap();
        let mut panel = Panel::default();
        let shown = dir
            .open()
            .run(PROFILE, FONT, &Limits::embedded(), &mut panel, [Select])
            .unwrap();
        assert_eq!(shown, first);
        assert!(panel.frames[1] == reference.frames[1]);
        assert_eq!(fs::read_to_string(&path).unwrap(), record);
    }
}
