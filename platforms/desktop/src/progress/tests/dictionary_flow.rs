use super::*;
use crate::window::handle_key;
use std::cell::Cell;
use winit::keyboard::{Key, NamedKey};

#[test]
fn dictionary_index_validation_can_stop_inside_one_source() {
    let fixture = DictionaryFixture::new();
    let path = fixture.write("Long", &[("sea", &b"Water"[..]); 1024]);
    let checks = Cell::new(0);
    let result = lookup::load_dictionary(&path, &|| {
        checks.set(checks.get() + 1);
        // Three opens, then two batches of 128 entries.
        checks.get() == 6
    });
    assert_eq!(result.err(), Some(LookupError::Io));
    assert_eq!(checks.get(), 6);
}

#[test]
fn cold_dictionary_miss_can_be_cancelled_and_retargeted_without_moving_the_book() {
    let fixture = DictionaryFixture::new();
    let mut paths = Vec::new();
    for i in 0..MAX_DICTIONARIES - 1 {
        paths.push(fixture.write(&format!("Source {i}"), &[("sea", &b"Water"[..]); 4096]));
    }
    paths.push(fixture.write("Last", &[("tide", b"Rising water")]));
    let frame = Frame::new(640, 800, 512000).unwrap();
    let mut view = trace_view(&frame, false);
    view.dictionary = DictionaryChain::from_settings(Some(&env::join_paths(paths).unwrap()), None);
    view.lifecycle(Cause::Open);
    let anchor = view.screen.anchor();

    // Even if the worker finishes before Esc, its result must be discarded.
    view.shortcut(Shortcut::Dictionary, &frame);
    view.command(Command::Select, &frame);
    assert!(view.pending_work());
    view.advance();
    assert!(view.lookup.pending());
    assert!(view.dictionary_title().unwrap().contains("Esc cancel"));
    assert!(view.overlay.definition().is_none());
    #[cfg(target_os = "macos")]
    assert!(
        view.accessible_page(&frame)
            .items
            .iter()
            .any(|s| s == "Cancel lookup")
    );
    assert_eq!(
        handle_key(&mut view, &Key::Named(NamedKey::Escape), &frame),
        Change::Closed
    );
    assert!(!view.lookup.pending());
    assert!(!view.menu_open());

    view.shortcut(Shortcut::Dictionary, &frame);
    view.command(Command::Select, &frame);
    view.advance();
    view.command(Command::Right, &frame);
    assert!(!view.lookup.pending());
    assert_eq!(
        view.overlay.selected_word(view.screen.reader()),
        Some("Tide")
    );
    view.command(Command::Select, &frame);
    settle_lookup(&mut view);
    assert_eq!(view.overlay.definition(), Some("Rising water"));
    assert!(view.dictionary_title().unwrap().contains("8/8 Last"));

    // Switching to a single source during a scan leaves the picker open.
    view.command(Command::Select, &frame);
    view.command(Command::Select, &frame);
    view.advance();
    view.shortcut(Shortcut::Dictionary, &frame);
    assert!(!view.lookup.pending());
    assert!(view.overlay.definition().is_none());
    view.command(Command::Select, &frame);
    settle_lookup(&mut view);
    assert!(
        view.overlay
            .definition()
            .unwrap()
            .starts_with("No definition found")
    );
    view.command(Command::Back, &frame);
    view.lifecycle(Cause::Close);
    assert_eq!(view.screen.anchor(), anchor);
    assert!(view.store.unwrap().0.is_empty());
    assert_eq!(
        view.events.log.iter().map(|e| e.cause).collect::<Vec<_>>(),
        [
            Cause::Open,
            Cause::Hidden,
            Cause::Shown,
            Cause::Hidden,
            Cause::Shown,
            Cause::Close,
        ]
    );
}

#[test]
fn fluid_dictionary_pages_and_retargets_the_same_word_without_leaving_the_modal() {
    use crate::window::window_click;
    let fixture = DictionaryFixture::new();
    let short = b"A sheltered stretch of water where ships can anchor safely.\n\n\
                  Also a place of refuge or safety.";
    let first = fixture.write("Coastal English", &[("harbour", short)]);
    let second = fixture.write(
        "Story notes",
        &[(
            "harbour",
            "Nell can see the harbour from the clock tower.\n"
                .repeat(40)
                .as_bytes(),
        )],
    );
    let paths = env::join_paths([first, second]).unwrap();
    let mut frame = Frame::new(760, 664, 760 * 664).unwrap();
    let mut view = trace_view(&frame, false);
    view.dictionary = DictionaryChain::from_settings(Some(&paths), None);
    view.lifecycle(Cause::Open);
    let anchor = view.screen.anchor();
    let reader = view.screen.reader();
    let mut start = reader.position();
    start.byte_offset += reader.page_text().find("harbour").unwrap() as u64;
    let mut selected = DictionaryOverlay::default();
    assert_eq!(selected.open_word(reader, start, "harbour"), Change::Opened);
    assert_eq!(view.show_dictionary(Some(selected), &frame), Change::Opened);
    settle_lookup(&mut view);
    let mut pixels = vec![0; 1040 * 700];
    let paint =
        |v: &dyn WindowView, pixels: &mut [u32]| v.paint_shelf(pixels, 1040, 0xfaf9f7, 0x22242a);
    paint(&view, &mut pixels);
    assert!(
        view.overlay
            .definition()
            .unwrap()
            .starts_with("A sheltered")
    );
    let first = pixels.clone();
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 140, 250),
        Change::Redraw
    );
    settle_lookup(&mut view);
    assert_eq!(
        view.overlay.selected_word(view.screen.reader()),
        Some("harbour")
    );
    assert!(view.overlay.definition().unwrap().starts_with("Nell"));
    paint(&view, &mut pixels);
    assert_ne!(pixels, first);
    let second = pixels.clone();
    // Consecutive keys can precede the next window redraw.
    assert_eq!(view.command(Command::Down, &frame), Change::Redraw);
    assert_eq!(view.command(Command::Up, &frame), Change::Redraw);
    paint(&view, &mut pixels);
    assert_eq!(pixels, second);
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 980, 660),
        Change::Redraw
    );
    paint(&view, &mut pixels);
    assert_ne!(pixels, second);
    assert_eq!(view.command(Command::Up, &frame), Change::Redraw);
    paint(&view, &mut pixels);
    assert_eq!(pixels, second);
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 100, 150),
        Change::Redraw
    );
    settle_lookup(&mut view);
    paint(&view, &mut pixels);
    assert_eq!(pixels, first);
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 370, 658),
        Change::Redraw
    );
    view.draw(&mut frame);
    paint(&view, &mut pixels);
    assert!(view.overlay.definition().is_none());
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 830, 630),
        Change::Redraw
    );
    settle_lookup(&mut view);
    assert!(
        view.overlay
            .definition()
            .unwrap()
            .starts_with("A sheltered")
    );
    paint(&view, &mut pixels);
    // Return to the picker. A gutter miss must not change the word.
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 370, 658),
        Change::Redraw
    );
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 90, 44),
        Change::None
    );
    assert_eq!(
        view.overlay.selected_word(view.screen.reader()),
        Some("harbour")
    );
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 350, 2),
        Change::None
    );
    assert!(view.overlay.is_open());
    // "Clock" is at x=137 on the page, 140 pixels inside the window.
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 277, 44),
        Change::Redraw
    );
    assert_eq!(
        view.overlay.selected_word(view.screen.reader()),
        Some("Clock")
    );
    settle_lookup(&mut view);
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 945, 38),
        Change::Closed
    );
    assert_eq!(view.screen.anchor(), anchor);
    assert!(view.store.unwrap().0.is_empty());
    assert_eq!(
        view.events.log.iter().map(|e| e.cause).collect::<Vec<_>>(),
        [Cause::Open, Cause::Hidden, Cause::Shown]
    );
}
