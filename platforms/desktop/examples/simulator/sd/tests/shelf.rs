use super::{Device, Display, Frame, Key::*, PixelFormat, card, fs, io, run, turns};
use sinopia_core::controls::draw_library;

#[derive(Default)]
struct Footers(Vec<Vec<u8>>);

fn strip(frame: &Frame) -> &[u8] {
    &frame.pixels()[(frame.height() - 32) * frame.stride()..]
}

impl Display for Footers {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(frame.format(), PixelFormat::Mono1);
        assert_eq!(frame.pixels().len(), 48_000);
        self.0.push(strip(frame).to_vec());
        Ok(())
    }
}

// Render the expected words with room to spare. Comparing through the last
// ink on each line catches clipping by the portrait edge or a landscape menu.
fn visible(actual: &[u8], text: &str) {
    let mut wide = Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap();
    draw_library(&mut wide, sinopia_fonts::SERIF, &[], None, "", text).unwrap();
    assert!(strip(&wide).iter().any(|&byte| byte != 255));
    let rows = actual.chunks_exact(actual.len() / 32);
    for (row, reference) in rows.zip(strip(&wide).chunks_exact(wide.stride())) {
        if let Some(end) = reference.iter().rposition(|&byte| byte != 255) {
            assert!(row.starts_with(&reference[..=end]), "Missing hint: {text}");
        }
    }
}

#[test]
fn keyboard_hints_fit_both_shelves_and_return_from_actions() {
    for device in [Device::X4Pro, Device::Waveshare] {
        let root = card();
        let mut panel = Footers::default();
        let keys = [Back, Menu, Back, Select];
        run(device, root.path(), &mut panel, keys.into_iter()).unwrap();
        let frames = panel.0;
        assert_eq!(frames.len(), 5);
        visible(
            &frames[1],
            "C BookOrbit · Enter open · M actions · Esc back",
        );
        visible(&frames[2], "Esc back");
        assert_eq!(frames[1], frames[3]);
        assert_eq!(frames[0], frames[4]);
        assert_eq!(turns(&root.path().join("Sinopia")), 0);
    }
}

#[test]
fn empty_card_can_reach_connect_without_opening_a_sample() {
    for device in [Device::X4Pro, Device::Waveshare] {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        crate::card::prepare(root, None).unwrap();
        let books = root.join("Books");
        fs::remove_file(books.join("The Tide Clock.epub")).unwrap();
        crate::card::prepare(root, None).unwrap();

        let mut panel = Footers::default();
        let keys = [Down, Select, Menu, Back, Connect];
        crate::run(device, root, &mut panel, keys.into_iter()).unwrap();
        assert_eq!(panel.0.len(), 2); // Empty shelf, then BookOrbit.
        visible(&panel.0[0], "C BookOrbit    ·    Q quit");
        assert_ne!(panel.0[0], panel.0[1]);
        assert!(books.read_dir().unwrap().next().is_none());
        assert!(root.join("Sinopia").read_dir().unwrap().next().is_none());
    }
}
