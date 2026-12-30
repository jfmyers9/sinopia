//! Real daily dispatch on a disposable card, including cold sleep between
//! validation batches. No wall-clock threshold or physical display needed.
use super::{
    CENTER_TAP, DEFINITION, DictionaryOverlay, Event, GREEN, Limits, NEXT, Panel, SECOND_ROW,
    SELECT, SERIF, WORDS, card, install,
};
use sinopia_core::Input;
use sinopia_esp32::{
    waveshare::Button,
    x4::daily::{Host, Input as Action, Reader},
};
use std::{
    fs,
    io::{self, Seek, SeekFrom, Write},
    path::Path,
};

struct Offline;

impl Host for Offline {
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }

    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}

fn boot<'a>(root: &'a Path, panel: &mut Panel) -> Reader<'a> {
    let mut reader = Reader::open(root, &mut Offline).unwrap();
    reader.start(panel).unwrap();
    reader
}

fn send(reader: &mut Reader<'_>, panel: &mut Panel, event: Event, updates: usize) {
    let before = panel.updates;
    let action = Action::Reader(event);
    assert_eq!(
        reader.is_page_turn(action),
        matches!(event, Event::Button(Button::Page(_)))
    );
    assert!(!reader.step(panel, action, &mut Offline).unwrap());
    assert_eq!(panel.updates, before + updates, "{event:?}");
}

fn final_key(index: &Path, byte: u8) {
    // Only the final batch reaches "green", NUL and two big-endian fields.
    let mut file = fs::File::options().write(true).open(index).unwrap();
    file.seek(SeekFrom::End(-14)).unwrap();
    file.write_all(&[byte]).unwrap();
}

#[derive(Clone, Copy, PartialEq)]
enum Visit {
    Cancel(usize),
    Sleep(usize),
    Damaged,
    Complete,
    Warm,
}

#[test]
fn repeated_large_lookup_cancels_sleeps_and_recovers_at_the_same_passage() {
    use Visit::*;
    let card = card::Card::new();
    fs::create_dir(card.0.join("Books")).unwrap();
    fs::write(card.0.join("Books/clock.epub"), card::EPUB).unwrap();
    let state = card.0.join("Sinopia");
    install(&state).unwrap();
    let index = state.join("dictionary4.idx");
    let mut panel = Panel::default();
    let mut reader = boot(&card.0, &mut panel);
    for event in [SELECT, SELECT, NEXT] {
        send(&mut reader, &mut panel, event, 1);
    }
    let session = reader.app().session();
    assert!(session.reader().page_text().starts_with("The Green Buoy"));
    let anchor = session.displayed().unwrap();
    let page = panel.crc;
    let progress = state.join(format!("{}.position", session.reader().book_id()));
    let mut turns = 1;
    let last = WORDS.div_ceil(64) - 1;
    for visit in [
        Cancel(0),
        Sleep(1),
        Cancel(last),
        Sleep(last),
        Complete,
        Warm,
        Damaged,
        Complete,
    ] {
        let saved = fs::read(&progress).unwrap();
        if visit == Damaged {
            final_key(&index, 0xff);
        }
        let pixels = reader.app().frame().pixels().as_ptr();
        send(&mut reader, &mut panel, GREEN, 1);
        send(
            &mut reader,
            &mut panel,
            Event::Touch(sinopia_core::touch::Gesture::Tap(75, 120)),
            1,
        );
        send(&mut reader, &mut panel, SECOND_ROW, 1);
        let hidden = reader.app().session().tools().totals();
        assert_eq!(hidden.turns, turns);
        let pending = match visit {
            Cancel(n) | Sleep(n) => n,
            Damaged | Complete => last,
            Warm => 0,
        };
        for _ in 0..pending {
            send(&mut reader, &mut panel, Event::Poll, 0);
        }
        assert_eq!(reader.loading(), visit != Warm);
        assert_eq!(reader.app().frame().pixels().as_ptr(), pixels);
        assert_eq!(reader.app().session().tools().totals(), hidden);
        match visit {
            Sleep(_) => {
                assert!(
                    reader
                        .step(&mut panel, Action::Sleep, &mut Offline)
                        .unwrap()
                );
                drop(reader);
                reader = boot(&card.0, &mut panel);
            }
            Cancel(_) => send(&mut reader, &mut panel, SECOND_ROW, 1),
            Damaged | Complete | Warm => {
                if visit != Warm {
                    send(&mut reader, &mut panel, Event::Poll, 1);
                }
                assert!(!reader.loading());
                let text = reader.app().session().reader();
                let mut expected = DictionaryOverlay::default();
                super::expected_source(&mut expected, 1);
                expected.enable_highlights();
                expected.open_at(text, 110, 50);
                if visit == Damaged {
                    expected.message_at_selection(
                        "Invalid dictionary. Replace the three files with a matching StarDict set.",
                    );
                } else {
                    expected.lookup_selected(text, |word| {
                        assert_eq!(word, "Green");
                        Ok(Some(DEFINITION.into()))
                    });
                }
                let mut reference = Limits::embedded().frame(480, 800).unwrap();
                assert!(expected.draw(text, &mut reference, SERIF).unwrap());
                assert!(reader.app().frame().pixels() == reference.pixels());
                send(&mut reader, &mut panel, CENTER_TAP, 1);
            }
        }
        assert!(reader.reading());
        assert_eq!(panel.crc, page);
        assert_eq!(reader.app().session().displayed(), Some(anchor));
        assert_eq!(reader.app().session().tools().totals().turns, turns);
        assert_eq!(fs::read(&progress).unwrap(), saved);
        // No idle poll between dismissal (or cold wake) and the first turn.
        send(&mut reader, &mut panel, NEXT, 1);
        assert_ne!(panel.crc, page);
        send(&mut reader, &mut panel, Event::Poll, 0);
        send(
            &mut reader,
            &mut panel,
            Event::Button(Button::Page(Input::Previous)),
            1,
        );
        turns += 2;
        assert_eq!(reader.app().session().tools().totals().turns, turns);
        assert_eq!(reader.app().session().displayed(), Some(anchor));
        assert_eq!(panel.crc, page);
        if visit == Damaged {
            final_key(&index, b'g');
        }
    }
}
