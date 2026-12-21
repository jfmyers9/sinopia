use super::*;
use sinopia_core::controls::{Command, LibraryRow, draw_library};
use sinopia_core::touch::{Direction, Gesture};
use sinopia_kindle::{PW5, PW6, filesystem::Library};
use sinopia_reader::Limits;

#[test]
fn shelf_shortcut_and_empty_instructions_follow_host_support() -> io::Result<()> {
    for (device, width, height, _) in PROFILES {
        let root = card();
        let mut panel = Panel::new(width, height);
        let mut expected = Frame::new(width as u16, height as u16, width * height).unwrap();
        let connected = cfg!(feature = "networking");
        let (page, footer) = if connected {
            (
                "C BookOrbit  ·  Page 1",
                "Tap to open  ·  Hold for actions  ·  Swipe to move",
            )
        } else {
            ("Page 1", "↑↓ Move   Menu Actions   Select Open   Back Exit")
        };
        let row = LibraryRow {
            title: "The Tide Clock",
            detail: "Sinopia",
            status: "",
        };
        draw_library(
            &mut expected,
            sinopia_fonts::SERIF,
            &[row],
            Some(0),
            page,
            footer,
        )
        .unwrap();
        run(device, root.path(), &mut panel, std::iter::empty())?;
        assert_eq!(panel.shown, 1);
        assert!(panel.last == expected.pixels(), "{device:?} shelf");
        run(device, root.path(), &mut panel, [Menu, Back].into_iter())?;
        assert_eq!(panel.shown, 4);
        assert!(panel.last == expected.pixels(), "{device:?} after actions");

        fs::remove_file(root.path().join("Books/The Tide Clock.epub"))?;
        let (shortcut, detail, footer) = if connected {
            (
                "C BookOrbit",
                "Use BookOrbit to browse and download books.",
                "Esc Exit",
            )
        } else {
            ("", "Add books and reopen the library.", "Back to exit")
        };
        let row = LibraryRow {
            title: "No EPUBs found",
            detail,
            status: "",
        };
        draw_library(
            &mut expected,
            sinopia_fonts::SERIF,
            &[row],
            None,
            shortcut,
            footer,
        )
        .unwrap();
        // The placeholder looks like a row but is never a selectable book.
        let keys = [
            Touch(Gesture::Tap(600, 250)),
            Touch(Gesture::Hold(600, 250)),
            Touch(Gesture::Swipe(Direction::Up)),
            Select,
            Back,
        ];
        run(device, root.path(), &mut panel, keys.into_iter())?;
        assert_eq!(panel.shown, 5);
        assert!(panel.last == expected.pixels(), "{device:?} empty shelf");
        assert_eq!(fs::read_dir(root.path().join("Sinopia"))?.count(), 0);
    }
    Ok(())
}

#[test]
fn shelf_hints_leave_the_reading_frame_and_back_sequence_unchanged() -> io::Result<()> {
    for (device, width, height, _) in PROFILES {
        let root = card();
        let mut panel = Panel::new(width, height);
        run(device, root.path(), &mut panel, [Select].into_iter())?;
        assert_eq!(panel.shown, 2);

        // Compare the same book against a standalone Kindle host without hints.
        let mut plain = Panel::new(width, height);
        let mut library = Library::open(&root.path().join("Books"), &root.path().join("Sinopia"))?;
        let limits = Limits {
            format: PixelFormat::Gray8,
            frame_bytes: width * height,
            ..Limits::embedded()
        };
        library
            .run(
                if device == Device::Pw5 { PW5 } else { PW6 },
                sinopia_fonts::SERIF,
                &limits,
                &mut plain,
                [Command::Select],
            )
            .unwrap();
        assert!(
            panel.last == plain.last,
            "{device:?} changed reading pixels"
        );

        let mut keys = [Select, Back, Back, Right].into_iter();
        run(device, root.path(), &mut panel, &mut keys)?;
        assert_eq!(keys.next(), Some(Right));
        assert_eq!(panel.shown, 5);
        run(device, root.path(), &mut plain, std::iter::empty())?;
        assert!(
            panel.last == plain.last,
            "{device:?} did not restore the shelf"
        );
        assert_eq!(turns(&root.path().join("Sinopia")), 0);
    }
    Ok(())
}
