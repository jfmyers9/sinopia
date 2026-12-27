use super::*;
use sinopia_core::{PixelFormat, Publication, TextStyle};
const SAMPLE: &[u8] = include_bytes!("../../../../examples/northern-reach.epub");
const FONT: &[u8] =
    include_bytes!("../../../sinopia-core/tests/fixtures/LiberationSerif-Regular.ttf");

#[test]
fn a_tap_and_button_selection_preview_the_same_note_without_a_turn() {
    for format in [PixelFormat::Mono1, PixelFormat::Gray8] {
        let mut frame = Frame::with_format(480, 800, format, 480 * 800).unwrap();
        let book = Publication::with_limits(SAMPLE, sinopia_core::EpubLimits::embedded()).unwrap();
        let reader =
            TextReader::from_publication(book.into(), 0, FONT, &frame, TextStyle::new(24)).unwrap();
        let before = reader.position();
        let byte = reader.page_text().find("tide table").unwrap();
        assert!(reader.may_link_at(byte));
        assert!(!reader.may_link_at(byte - 1));
        assert!(!reader.may_link_at(byte + "tide table".len()));
        reader.render_highlights(&mut frame, &[]);
        let plain = frame.pixels().to_vec();
        reader.underline_links(&mut frame);
        assert!(plain != frame.pixels());
        let (x, y) = (0..800)
            .step_by(8)
            .flat_map(|y| (0..480).step_by(4).map(move |x| (x, y)))
            .find(|&(x, y)| reader.page_byte_at(x, y) == Some(byte))
            .unwrap();
        let mut note = Panel::at(&reader, x, y).unwrap();
        assert_eq!(note.title(), "Footnote");
        assert!(note.text().starts_with("High water"));
        assert_eq!(note.items().next(), Some("Return to the bell"));
        let mut list = Panel::list(&reader);
        assert_eq!(list.command(&reader, Command::Select), Action::Stay);
        assert_eq!(list.text(), note.text());
        assert_eq!(list.command(&reader, Command::Back), Action::Stay);
        assert_eq!(list.command(&reader, Command::Back), Action::Close);
        note.draw(&mut frame, reader.body_font(), reader.font_size());
        assert_eq!(note.tap(&reader, 70, 50), Action::Close);
        let target = note.target().unwrap();
        assert_eq!(target.chapter, Some(1));
        assert_eq!(note.command(&reader, Command::Select), Action::Jump(target));
        assert_eq!(note.choose(&reader, 0), Action::Stay);
        assert_eq!(note.target().unwrap().chapter, Some(0));
        assert_eq!(note.command(&reader, Command::Back), Action::Stay);
        assert_eq!(note.target(), Some(target));
        assert_eq!(before, reader.position());
    }
}

#[test]
fn the_chapter_cap_does_not_hide_a_late_note_from_buttons_or_touch() {
    let data = include_bytes!("../../../sinopia-core/tests/fixtures/late-note.epub");
    for format in [PixelFormat::Mono1, PixelFormat::Gray8] {
        let frame = Frame::with_format(480, 800, format, 384000).unwrap();
        let book =
            Publication::with_limits(&data[..], sinopia_core::EpubLimits::embedded()).unwrap();
        let source = book.fragment_position(0, "late").unwrap();
        let target = book.fragment_position(1, "target").unwrap();
        let mut reader =
            TextReader::from_publication(book.into(), 0, FONT, &frame, TextStyle::new(24)).unwrap();
        assert!(reader.restore_position(source));
        let origin = reader.position();
        let byte = reader.page_text().find("Last note").unwrap();
        let (x, y) = (0..800)
            .step_by(8)
            .flat_map(|y| (0..480).step_by(4).map(move |x| (x, y)))
            .find(|&(x, y)| reader.page_byte_at(x, y) == Some(byte))
            .unwrap();
        let mut tap = Panel::at(&reader, x, y).unwrap();
        let mut list = Panel::list(&reader);
        assert_eq!(list.items().next(), Some("Last note"));
        assert_eq!(list.command(&reader, Command::Select), Action::Stay);
        for panel in [&mut tap, &mut list] {
            assert_eq!(panel.text(), "The bell was bronze.");
            assert_eq!(
                panel.command(&reader, Command::Select),
                Action::Jump(target)
            );
        }
        assert_eq!(reader.position(), origin);
    }
}
