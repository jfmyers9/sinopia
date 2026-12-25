use super::*;
use crate::{
    TextReader, TextStyle,
    controls::{Change, Command::*, ReaderScreen, TypeSettings},
    touch::{Direction, Gesture::*},
};
use core::cell::Cell;

const FONT: &[u8] = include_bytes!("../../../tests/fixtures/LiberationSerif-Regular.ttf");

#[derive(Default)]
struct Catalog {
    applied: Cell<usize>,
    missing: bool,
}

impl TypeCatalog for Catalog {
    fn font_count(&self) -> usize {
        2
    }

    fn font_name(&self, index: usize) -> &str {
        ["Liberation Serif", "Liberation Sans"][index]
    }

    fn font_bytes(&self, index: usize) -> Option<&[u8]> {
        (index == 0 || !self.missing).then_some(FONT)
    }

    fn applied(&self, _: TypeSettings) {
        self.applied.set(self.applied.get() + 1);
    }
}

fn frame() -> Frame {
    Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap()
}

fn open<'a>(frame: &Frame, catalog: &'a Catalog) -> ReaderScreen<'a> {
    let text = "Sur l’île, la marée monte et le vent se lève.\n".repeat(160);
    let style = TextStyle::new(24);
    let reader = TextReader::new(text, FONT, frame, style).unwrap();
    let mut screen =
        ReaderScreen::with_typography(reader, catalog, TypeSettings { font: 0, style });
    assert_eq!(screen.handle(Right, frame), Ok(Change::Turned));
    screen.handle(Menu, frame).unwrap();
    screen
}

#[test]
fn outlined_buttons_match_taps_and_gutters_do_nothing() {
    let catalog = Catalog::default();
    let mut frame = frame();
    let mut screen = open(&frame, &catalog);
    screen.render(&mut frame, FONT).unwrap();
    let original = screen.menu_draft();
    for event in [
        Hold(350, 304),
        Swipe(Direction::Left),
        Tap(240, 219),
        Tap(240, 257),
        Tap(240, 496 - 22),
        Tap(u16::MAX, u16::MAX),
    ] {
        assert_eq!(screen.type_touch(&frame, event), None);
    }
    for y in [304, 352, 400, 448] {
        for x in [55, 160, 240, 319, 424] {
            assert_eq!(screen.type_touch(&frame, Tap(x, y)), None);
        }
    }
    assert_eq!(screen.menu_draft(), original);
    for (i, y) in [304u16, 352, 400, 448, 496, 544].into_iter().enumerate() {
        for x in [56, 159, 320, 423] {
            let command = match i {
                4 => Select,
                5 => Back,
                _ if x < 240 => Left,
                _ => Right,
            };
            for dy in [y - 21, y + 20] {
                assert_eq!(frame.gray_at(x as usize, dy as usize), 0);
                assert_eq!(screen.type_touch(&frame, Tap(x, dy)), Some(command));
                assert_eq!(screen.menu_draft().unwrap().1, i);
            }
            for dy in [y - 22, y + 21] {
                assert_eq!(frame.gray_at(x as usize, dy as usize), 255);
                assert_eq!(screen.type_touch(&frame, Tap(x, dy)), None);
            }
        }
    }
    assert_eq!(catalog.applied.get(), 0);
}

#[test]
fn touch_and_keys_have_the_same_draft_focus_and_anchor() {
    let catalog = Catalog::default();
    let mut frame = frame();
    let buffer = frame.pixels().as_ptr();
    let mut keys = open(&frame, &catalog);
    let mut touch = open(&frame, &catalog);
    let anchor = keys.anchor();
    let original = keys.settings();
    for (i, (x, y)) in [(350, 304), (320, 352), (144, 400), (336, 448)]
        .into_iter()
        .enumerate()
    {
        if i > 0 {
            assert_eq!(keys.cycle_type_field(), Change::Redraw);
        }
        let key = if x < 240 { Left } else { Right };
        assert_eq!(keys.handle(key, &frame), Ok(Change::Redraw));
        let command = touch.type_touch(&frame, Tap(x, y)).unwrap();
        assert_eq!(touch.handle(command, &frame), Ok(Change::Redraw));
        assert_eq!(touch.menu_draft(), keys.menu_draft());
        assert_eq!(touch.settings(), original);
        assert_eq!(touch.anchor(), anchor);
        keys.render(&mut frame, FONT).unwrap();
        let pixels = frame.pixels().to_vec();
        touch.render(&mut frame, FONT).unwrap();
        assert!(frame.pixels() == pixels);
        for (row, &center) in CENTRES.iter().enumerate() {
            for x in [64, 416] {
                assert_eq!(frame.gray_at(x, center), if i == row { 0 } else { 255 });
            }
        }
    }
    assert_eq!(catalog.applied.get(), 0);
    let (draft, _) = touch.menu_draft().unwrap();
    assert_eq!(
        draft,
        TypeSettings {
            font: 1,
            style: TextStyle {
                font_size: 25,
                margin: 29,
                line_gap: 7
            }
        }
    );
    for y in [496, 544] {
        keys.handle(Down, &frame).unwrap();
        keys.render(&mut frame, FONT).unwrap();
        assert_eq!(frame.gray_at(64, y), 0);
    }
    assert_eq!(keys.handle(Select, &frame), Ok(Change::Closed));
    assert_eq!(keys.settings(), original);
    assert_eq!(keys.anchor(), anchor);
    assert_eq!(catalog.applied.get(), 0);
    let apply = touch.type_touch(&frame, Tap(240, 496)).unwrap();
    assert_eq!(touch.handle(apply, &frame), Ok(Change::Reflow));
    assert_eq!(touch.settings(), draft);
    assert_eq!(touch.anchor(), anchor);
    assert!(
        touch
            .reader()
            .page_range()
            .contains(&(anchor.byte_offset as usize))
    );
    assert_eq!(catalog.applied.get(), 1);
    assert_eq!(frame.pixels().as_ptr(), buffer);
    for key in [Right, Left] {
        assert_eq!(touch.handle(key, &frame), Ok(Change::Turned));
    }
}

#[test]
fn failed_apply_can_be_cancelled_without_changing_the_book() {
    let catalog = Catalog {
        missing: true,
        ..Default::default()
    };
    let mut frame = frame();
    let mut screen = open(&frame, &catalog);
    let position = screen.anchor();
    let settings = screen.settings();
    for tap in [Tap(336, 304), Tap(350, 352), Tap(240, 496)] {
        let command = screen.type_touch(&frame, tap).unwrap();
        assert_eq!(screen.handle(command, &frame), Ok(Change::Redraw));
        screen.render(&mut frame, FONT).unwrap();
    }
    assert_eq!(
        screen.menu.as_ref().unwrap().error,
        Some(TextError::InvalidFont)
    );
    let command = screen.type_touch(&frame, Tap(240, 544)).unwrap();
    assert_eq!(screen.handle(command, &frame), Ok(Change::Closed));
    assert_eq!(screen.settings(), settings);
    assert_eq!(screen.anchor(), position);
    assert_eq!(catalog.applied.get(), 0);
}

#[test]
fn narrow_landscape_gray_and_size_only_keep_list_geometry() {
    let catalog = Catalog::default();
    for (w, h, format) in [
        (192, 960, PixelFormat::Mono1),
        (800, 480, PixelFormat::Mono1),
        (480, 800, PixelFormat::Gray8),
    ] {
        let mut frame = Frame::with_format(w, h, format, 384_000).unwrap();
        let mut screen = open(&frame, &catalog);
        screen.render(&mut frame, FONT).unwrap();
        let unit = crate::touch::list_unit(&frame, 6) as u16;
        for (tap, command) in [
            (Tap(w / 2, h / 2 - 4 * unit), Right),
            (Tap(w / 2 - 1, h / 2), Left),
            (Tap(w / 2, h / 2 + 4 * unit), Select),
            (Tap(w / 2, h / 2 + 6 * unit), Back),
        ] {
            assert_eq!(screen.type_touch(&frame, tap), Some(command));
        }
    }
    let mut frame = frame();
    let mut size = ReaderScreen::new(open(&frame, &catalog).reader, FONT, 24);
    size.handle(Menu, &frame).unwrap();
    size.render(&mut frame, FONT).unwrap();
    assert_eq!(size.type_touch(&frame, Tap(310, 376)), Some(Right));
    assert_eq!(size.type_touch(&frame, Tap(240, 424)), Some(Select));
    assert_eq!(size.type_touch(&frame, Tap(240, 472)), Some(Back));
}

#[test]
fn large_values_fit_and_hardware_labels_do_not_cover_the_draft() {
    let face = FontRef::try_from_slice(FONT).unwrap().into_scaled(21.0);
    for text in ["Size  65535 px", "Margins  65535 px", "Line gap  65535 px"] {
        assert_eq!(line_len(&face, text, 150.0), text.len(), "{text}");
    }
    let catalog = Catalog::default();
    let mut frame = frame();
    let mut screen = open(&frame, &catalog);
    screen.menu.as_mut().unwrap().draft.style = TextStyle {
        font_size: u16::MAX,
        margin: u16::MAX,
        line_gap: u16::MAX,
    };
    screen.render(&mut frame, FONT).unwrap();
    let original = frame.pixels().to_vec();
    let labels = TypeLabels {
        smaller: "↑−",
        larger: "↓+",
        apply: "Hold Up+Down for row",
        cancel: "Mid · tap set / hold cancel",
    };
    screen.render_with_labels(&mut frame, FONT, labels).unwrap();
    let stride = frame.stride();
    for y in 280..472 {
        let values = y * stride + 20..y * stride + 40;
        assert_eq!(&frame.pixels()[values.clone()], &original[values]);
    }
    for y in [304, 496, 544] {
        let line = (y - 21) * stride..(y + 21) * stride;
        assert!(frame.pixels()[line.clone()] != original[line]);
    }
}
