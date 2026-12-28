//! Home can cover a pending lookup. Exercise the daily router, including the
//! distinction between the touch controller's Home pad and held Previous.
use super::{
    BODY, Card, Contact, DictionaryOverlay, EPUB, Event, GREEN, Host, PADDING_BYTES, Panel, SERIF,
    Tap, copies, daily, fs, install,
};
use daily::Input::{self, Reader};
use sinopia_core::Input::{Next, Previous};
use sinopia_esp32::waveshare::Button::{HoldMiddle, Middle, Page};
use sinopia_reader::Limits;

const DEFINE: Input = Reader(Event::Touch(Tap(75, 120)));
const HOLD: Input = Reader(Event::Touch(GREEN));
const POLL: Input = Reader(Event::Poll);
const FIRST: Input = Reader(Event::Touch(Tap(240, 400)));
const SECOND: Input = Reader(Event::Touch(Tap(240, 448)));
const CONTINUE: Input = Reader(Event::Touch(Tap(240, 438)));
const LIBRARY: Input = Reader(Event::Touch(Tap(128, 646)));
const NEXT: Input = Reader(Event::Button(Page(Next)));
const PREV: Input = Reader(Event::Button(Page(Previous)));

fn home_pad() -> Input {
    let mut contact = Contact::default();
    assert_eq!(contact.report(&[0x90], 10), None);
    let input = Input::from_touch(contact.report(&[0x80], 90).unwrap());
    assert_eq!(input, Input::Home);
    input
}

fn send(reader: &mut daily::Reader<'_>, panel: &mut Panel, input: Input, updates: usize) {
    let before = panel.accepted;
    assert_eq!(reader.is_page_turn(input), matches!(input, NEXT | PREV));
    assert!(!reader.step(panel, input, &mut Host).unwrap());
    assert_eq!(panel.accepted, before + updates, "{input:?}");
}

fn dictionaries(card: &Card) {
    let state = card.0.join("Sinopia");
    install(card, 257, BODY);
    for ext in ["ifo", "idx", "dict"] {
        fs::rename(
            state.join(format!("dictionary.{ext}")),
            state.join(format!("dictionary3.{ext}")),
        )
        .unwrap();
    }
    // Slot 1 looks healthy until the final record of the third batch.
    install(card, 129, "Must never appear");
    let index = state.join("dictionary.idx");
    let mut bytes = fs::read(&index).unwrap();
    bytes[128 * PADDING_BYTES] = 0xff;
    fs::write(index, bytes).unwrap();
}

fn check_result(reader: &daily::Reader<'_>, damaged: bool) {
    let text = reader.app().session().reader();
    let mut overlay = DictionaryOverlay::default();
    use sinopia_core::dictionary::SlotSelection;
    let SlotSelection::Choose(mut picker) = SlotSelection::probe(|i| matches!(i, 0 | 2)) else {
        unreachable!()
    };
    assert!(picker.focus_row(usize::from(!damaged)));
    overlay.set_sources(picker);
    overlay.enable_highlights();
    overlay.open_at(text, 110, 50);
    if damaged {
        overlay.message_at_selection(
            "Invalid dictionary. Replace the three files with a matching StarDict set.",
        );
    } else {
        overlay.lookup_selected(text, |word| {
            assert_eq!(word, "Green");
            Ok(Some(BODY.into()))
        });
    }
    let mut expected = Limits::embedded().frame(480, 800).unwrap();
    assert!(overlay.draw(text, &mut expected, SERIF).unwrap());
    assert!(reader.app().frame().pixels() == expected.pixels());
}

#[test]
fn home_stops_lookup_and_switches_without_stale_results_or_lost_turns() {
    let card = Card::new();
    fs::create_dir(card.0.join("Books")).unwrap();
    fs::write(card.0.join("Books/clock.epub"), EPUB).unwrap();
    dictionaries(&card);
    let mut panel = Panel::default();
    let mut reader = daily::Reader::open(&card.0, &mut Host).unwrap();
    reader.start(&mut panel).unwrap();
    for input in [LIBRARY, Reader(Event::Button(Middle)), NEXT] {
        send(&mut reader, &mut panel, input, 1);
    }
    let session = reader.app().session();
    assert!(session.reader().page_text().starts_with("The Green Buoy"));
    let id = session.reader().book_id();
    let green = session.displayed().unwrap();
    let page = panel.last;
    let progress = card.0.join(format!("Sinopia/{id}.position"));
    let history = card.0.join(format!("Sinopia/statistics/{id}.txt"));
    let mut turns = 1;

    // Alternate slots, interrupt at different points, and also leave the
    // completed error and definition. Only actual turns may change position.
    for (slot, polls, via_shelf) in [
        (SECOND, 0, false),
        (FIRST, 2, true),
        (SECOND, 4, true),
        (FIRST, 3, false),
        (SECOND, 5, false),
    ] {
        let saved = copies(&progress);
        send(&mut reader, &mut panel, HOLD, 1);
        send(&mut reader, &mut panel, DEFINE, 1);
        let hidden = reader.app().session().tools().totals();
        let stats = copies(&history);
        assert_eq!(hidden.turns, turns);
        send(&mut reader, &mut panel, slot, 1);
        let batches = if slot == FIRST { 3 } else { 5 };
        for n in 1..=polls {
            assert!(reader.loading());
            send(&mut reader, &mut panel, POLL, usize::from(n == batches));
        }
        assert_eq!(reader.loading(), polls < batches);
        if polls == batches {
            check_result(&reader, slot == FIRST);
        }
        send(&mut reader, &mut panel, home_pad(), 1);
        assert!(!reader.loading() && !reader.reading());
        send(&mut reader, &mut panel, home_pad(), 0);
        for _ in 0..=batches {
            send(&mut reader, &mut panel, POLL, 0);
        }
        if via_shelf {
            send(&mut reader, &mut panel, LIBRARY, 1);
            assert!(reader.app().session().library_open());
            assert!(!reader.app().session().tools().active());
            send(&mut reader, &mut panel, home_pad(), 1);
        }
        send(&mut reader, &mut panel, CONTINUE, 1);
        assert!(reader.reading());
        assert_eq!(panel.last, page);
        assert_eq!(reader.app().session().displayed(), Some(green));
        assert_eq!(reader.app().session().tools().totals(), hidden);
        assert_eq!(copies(&progress), saved);
        assert_eq!(copies(&history), stats);
        send(&mut reader, &mut panel, NEXT, 1);
        assert_ne!(panel.last, page);
        send(&mut reader, &mut panel, PREV, 1);
        turns += 2;
        assert_eq!(reader.app().session().tools().totals().turns, turns);
        assert_eq!(panel.last, page);
    }

    // Held Previous dismisses directly. Home can then cover a new job
    // during deep sleep, which must discard it across the cold restart.
    for input in [HOLD, DEFINE, SECOND, Reader(Event::Button(HoldMiddle))] {
        send(&mut reader, &mut panel, input, 1);
    }
    assert!(reader.reading());
    assert_eq!(panel.last, page);
    for input in [HOLD, DEFINE, FIRST, POLL, home_pad()] {
        send(&mut reader, &mut panel, input, usize::from(input != POLL));
    }
    let saved = copies(&progress);
    assert!(reader.step(&mut panel, Input::Sleep, &mut Host).unwrap());
    drop(reader);
    let mut reader = daily::Reader::open(&card.0, &mut Host).unwrap();
    reader.start(&mut panel).unwrap();
    assert!(reader.reading());
    assert_eq!(reader.app().session().displayed(), Some(green));
    assert_eq!(reader.app().session().tools().totals().turns, turns);
    assert_eq!(copies(&progress), saved);
    assert_eq!(panel.last, page);
    send(&mut reader, &mut panel, NEXT, 1);
    assert_eq!(reader.app().session().tools().totals().turns, turns + 1);
}
