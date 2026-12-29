//! Release timing from Define to presented result, including SD adapter,
//! layout, page painting and checksum. Excludes e-ink and scheduler waits.
//! Use a local, unpacked GCIDE directory. Only copies in a test card change.
use super::*;
use sinopia_core::dictionary::StarDict;
use sinopia_storage::FileReader;
use std::{env, time::Instant};

fn send(reader: &mut daily::Reader<'_>, panel: &mut Panel, event: Event) {
    assert!(
        !reader
            .step(panel, daily::Input::Reader(event), &mut Host)
            .unwrap()
    );
}

fn boot<'a>(card: &'a Card, panel: &mut Panel) -> daily::Reader<'a> {
    let mut reader = daily::Reader::open(&card.0, &mut Host).unwrap();
    reader.start(panel).unwrap();
    if !reader.reading() {
        for _ in 0..2 {
            send(&mut reader, panel, Event::Button(Button::Middle));
        }
        send(&mut reader, panel, Event::Button(Button::Page(Input::Next)));
    }
    assert!(
        reader
            .app()
            .session()
            .reader()
            .page_text()
            .starts_with("The Green Buoy")
    );
    reader
}

fn turns(reader: &mut daily::Reader<'_>, panel: &mut Panel, label: &str) {
    let page = panel.last;
    let mut us = [0; 24];
    for (i, time) in us.iter_mut().enumerate() {
        let key = if i % 2 == 0 {
            Input::Next
        } else {
            Input::Previous
        };
        let t = Instant::now();
        send(reader, panel, Event::Button(Button::Page(key)));
        *time = t.elapsed().as_micros();
        if i % 2 == 0 {
            assert_ne!(panel.last, page);
        } else {
            assert_eq!(panel.last, page);
        }
    }
    println!("TURNS {label} {us:?}");
}

fn lookup(reader: &mut daily::Reader<'_>, panel: &mut Panel, expected: &[u8], label: &str) {
    let page = panel.last;
    let anchor = reader.app().session().displayed();
    let turns = reader.app().session().tools().totals().turns;
    let mut polls = 0;
    let before = panel.accepted;
    let mut micros = 0;
    // Begin measuring before selection allocates its preview so releasing it
    // during Define cannot obscure the decompression peak. Time Define only.
    let heap = allocation_counter::measure(|| {
        send(reader, panel, Event::Touch(GREEN));
        let start = Instant::now();
        send(reader, panel, Event::Touch(Tap(75, 120)));
        while reader.loading() {
            send(reader, panel, Event::Poll);
            polls += 1;
            assert!(polls < 4096);
        }
        micros = start.elapsed().as_micros();
    });
    println!(
        "DEFINE {label} us={micros} peak={} polls={polls}",
        heap.bytes_max
    );
    assert!(
        reader.app().frame().pixels() == expected,
        "expected GCIDE definition"
    );
    assert_eq!(panel.accepted - before, if label == "cold" { 3 } else { 2 });
    assert_eq!(polls > 0, label == "cold");
    assert!(heap.bytes_max < 256 * 1024);
    send(reader, panel, Event::Touch(Tap(240, 400)));
    assert_eq!(page, panel.last);
    assert_eq!(anchor, reader.app().session().displayed());
    assert_eq!(turns, reader.app().session().tools().totals().turns);
}

#[test]
#[ignore = "requires SINOPIA_GCIDE directory with original stardict.{ifo,idx,dict.dz,syn}"]
fn gcide() {
    let dir = std::path::PathBuf::from(env::var_os("SINOPIA_GCIDE").unwrap());
    let card = Card::new();
    let books = card.0.join("Books");
    fs::create_dir(&books).unwrap();
    fs::write(books.join("clock.epub"), EPUB).unwrap();
    let mut panel = Panel::default();
    let mut reader = boot(&card, &mut panel);
    turns(&mut reader, &mut panel, "absent");
    let destination = card.0.join("Sinopia/Dictionaries/GCIDE");
    fs::create_dir_all(&destination).unwrap();
    for name in [
        "stardict.ifo",
        "stardict.idx",
        "stardict.dict.dz",
        "stardict.syn",
    ] {
        fs::copy(dir.join(name), destination.join(name)).unwrap();
    }
    // Independent direct core lookup, bypassing discovery, cache and storage dispatch.
    let file =
        |ext: &str| FileReader::from(fs::File::open(dir.join(format!("stardict.{ext}"))).unwrap());
    let dictionary = StarDict::begin_open(file("ifo"), file("idx"), file("dict.dz"), 65536)
        .unwrap()
        .with_synonyms(file("syn"))
        .unwrap()
        .finish()
        .unwrap();
    let green = dictionary.lookup("Green").unwrap().unwrap();
    assert!(green.contains("Green") && !green.contains("<span"));
    let mut expected = Limits::embedded().frame(480, 800).unwrap();
    let mut overlay = DictionaryOverlay::default();
    overlay.enable_highlights();
    let text = reader.app().session().reader();
    overlay.open_at(text, 110, 50);
    overlay.lookup_selected(text, |word| {
        assert_eq!(word, "Green");
        Ok(Some(green))
    });
    assert!(overlay.draw(text, &mut expected, SERIF).unwrap());
    lookup(&mut reader, &mut panel, expected.pixels(), "cold");
    for _ in 0..12 {
        lookup(&mut reader, &mut panel, expected.pixels(), "warm");
    }
    turns(&mut reader, &mut panel, "installed");
    drop(reader);
    for _ in 0..6 {
        let mut reader = boot(&card, &mut panel);
        lookup(&mut reader, &mut panel, expected.pixels(), "restored");
    }
}
