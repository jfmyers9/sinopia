//! Offline daily reader soak. Count requested Rust heap on the test thread,
//! excluding fixture setup, stack, allocator overhead, OS buffers and hardware.
#![cfg(all(feature = "sdcard", not(target_os = "espidf")))]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use sinopia_core::{Display, Frame, Input as Page, ReadingPosition, touch::Gesture};
use sinopia_esp32::{
    checksum,
    waveshare::Button,
    x4::{
        Event,
        daily::{Host, Input, Reader},
    },
};
use std::{env, fs, io, path::Path, process::Command};

struct Offline;

impl Host for Offline {
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }

    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}

#[derive(Default)]
struct Panel(u32);

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.0 = checksum(frame);
        Ok(())
    }
}

const SELECT: Input = Input::Reader(Event::Button(Button::Middle));
const BACK: Input = Input::Reader(Event::Button(Button::HoldMiddle));
const NEXT: Input = Input::Reader(Event::Button(Button::Page(Page::Next)));
const PREVIOUS: Input = Input::Reader(Event::Button(Button::Page(Page::Previous)));

fn tap(x: u16, y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(x, y)))
}

fn boot<'a>(root: &'a Path, panel: &mut Panel) -> Reader<'a> {
    let mut reader = Reader::open(root, &mut Offline).unwrap();
    reader.start(panel).unwrap();
    reader
}

fn send(reader: &mut Reader<'_>, panel: &mut Panel, input: Input) {
    assert!(!reader.step(panel, input, &mut Offline).unwrap());
}

struct Passage {
    anchor: ReadingPosition,
    pixels: u32,
    turns: u64,
}

impl Passage {
    fn check(&self, reader: &Reader<'_>, panel: &Panel) {
        let session = reader.app().session();
        assert!(reader.reading());
        assert_eq!(session.displayed(), Some(self.anchor));
        assert_eq!(panel.0, self.pixels);
        assert_eq!(session.tools().totals().turns, self.turns);
    }

    fn cycle(&mut self, reader: &mut Reader<'_>, panel: &mut Panel) {
        send(reader, panel, Input::Home);
        let home = panel.0;
        let paused = reader.app().session().tools().totals();
        send(reader, panel, tap(200, 558)); // Reading stats
        assert_ne!(panel.0, home);
        send(reader, panel, tap(63, 40));
        assert_eq!(panel.0, home);
        assert_eq!(reader.app().session().tools().totals(), paused);
        send(reader, panel, tap(246, 438));
        self.check(reader, panel);

        send(reader, panel, SELECT);
        let menu = panel.0;
        send(reader, panel, tap(92, 475)); // Contents
        assert_ne!(panel.0, menu);
        let contents = panel.0;
        send(reader, panel, NEXT);
        assert_ne!(panel.0, contents);
        send(reader, panel, BACK);
        self.check(reader, panel);

        let settings = reader.app().session().screen().settings();
        send(reader, panel, SELECT);
        send(reader, panel, tap(388, 475)); // Typography
        send(reader, panel, NEXT);
        let draft = panel.0;
        assert_ne!(draft, menu);
        assert_eq!(reader.app().session().screen().settings(), settings);
        send(reader, panel, PREVIOUS);
        assert_ne!(panel.0, draft);
        send(reader, panel, BACK);
        assert_eq!(reader.app().session().screen().settings(), settings);
        self.check(reader, panel);

        for input in [
            SELECT,
            tap(240, 475),
            tap(385, 218),
            BACK,
            tap(240, 775),
            BACK,
        ] {
            send(reader, panel, input);
        }
        self.check(reader, panel);

        // Hold "Green" in the second chapter. A one-entry dictionary
        // completes in the opening frame, without a background poll.
        send(
            reader,
            panel,
            Input::Reader(Event::Touch(Gesture::Hold(110, 50))),
        );
        assert!(reader.selecting());
        send(reader, panel, tap(75, 120));
        assert!(reader.app().session().tools().active());
        assert!(!reader.loading());
        send(reader, panel, tap(240, 400));
        self.check(reader, panel);

        send(reader, panel, NEXT);
        assert_ne!(reader.app().session().displayed(), Some(self.anchor));
        assert_eq!(
            reader.app().session().tools().totals().turns,
            self.turns + 1
        );
        send(reader, panel, PREVIOUS);
        self.turns += 2;
        self.check(reader, panel);
    }
}

// Keep one continuous balance over disjoint measurements. A phase may free
// objects from an earlier phase, so its local peak starts at the prior balance.
#[derive(Default)]
struct Heap {
    live: i64,
    blocks: i64,
    peak: i64,
}

impl Heap {
    fn phase<T>(&mut self, run: impl FnOnce() -> T) -> T {
        let mut result = None;
        let usage = allocation_counter::measure(|| result = Some(run()));
        self.peak = self.peak.max(self.live + usage.bytes_max as i64);
        self.live += usage.bytes_current;
        self.blocks += usage.count_current;
        result.unwrap()
    }
}

#[test]
fn daily_cycles_keep_a_stable_heap_and_resume_the_same_passage() {
    // Cold mount prints a book ID. libtest's growing capture buffer would
    // survive reader teardown, so run this single-test binary uncaptured.
    if !env::args_os().any(|arg| arg == "--nocapture") {
        let output = Command::new(env::current_exe().unwrap())
            .arg("--nocapture")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let card = card::Card::new();
    fs::write(
        card.0.join("clock.epub"),
        include_bytes!("support/cover.epub"),
    )
    .unwrap();
    let state = card.0.join("Sinopia");
    fs::create_dir(&state).unwrap();
    fs::write(
        state.join("dictionary.ifo"),
        "StarDict's dict ifo file\nversion=3.0.0\nbookname=Marine\n\
         wordcount=1\nidxfilesize=14\nsametypesequence=m\n",
    )
    .unwrap();
    fs::write(state.join("dictionary.idx"), b"green\0\0\0\0\0\0\0\0\x05").unwrap();
    fs::write(state.join("dictionary.dict"), b"Color").unwrap();

    let mut panel = Panel::default();
    let mut reader = boot(&card.0, &mut panel);
    for input in [SELECT, SELECT, NEXT] {
        send(&mut reader, &mut panel, input);
    }
    // Save a multi-word highlight, then reflow it before every cold mount.
    for input in [
        SELECT,
        tap(240, 475),
        tap(350, 135),
        SELECT,
        NEXT,
        SELECT,
        SELECT,
        tap(388, 475),
        tap(240, 608),
        tap(420, 512),
        tap(420, 576),
        tap(340, 748),
        tap(340, 748),
    ] {
        send(&mut reader, &mut panel, input);
    }
    let session = reader.app().session();
    assert!(session.reader().layout_options().bold && session.reader().layout_options().hyphenate);
    assert!(session.reader().page_text().starts_with("The Green Buoy"));
    assert_eq!(
        sinopia_device::annotations::Marks::load(&state, session.reader().book_id())
            .unwrap()
            .entries()[0]
            .excerpt,
        "The Green"
    );
    let mut passage = Passage {
        anchor: session.displayed().unwrap(),
        pixels: panel.0,
        turns: 1,
    };
    passage.check(&reader, &panel);
    assert!(reader.step(&mut panel, Input::Sleep, &mut Offline).unwrap());
    drop(reader);

    const BOOTS: usize = 10;
    const CYCLES: usize = 3;
    let mut baseline = None;
    let mut first_peak = None;
    let mut high = 0;
    for _ in 0..BOOTS {
        let mut heap = Heap::default();
        let mut reader = heap.phase(|| boot(&card.0, &mut panel));
        passage.check(&reader, &panel);
        for _ in 0..CYCLES {
            heap.phase(|| passage.cycle(&mut reader, &mut panel));
            // Every sample is taken after visiting every overlay at least once.
            let steady = (heap.live, heap.blocks);
            assert!(heap.live >= 48_000);
            assert_eq!(steady, *baseline.get_or_insert(steady));
        }
        heap.phase(|| {
            assert!(reader.step(&mut panel, Input::Sleep, &mut Offline).unwrap());
            drop(reader);
        });
        assert_eq!((heap.live, heap.blocks), (0, 0));
        // Allow small transient differences in formatted history fields.
        assert!(heap.peak <= *first_peak.get_or_insert(heap.peak) + 1024);
        high = high.max(heap.peak);
    }
    passage.check(&boot(&card.0, &mut panel), &panel);
    eprintln!(
        "{BOOTS} boots x {CYCLES} cycles, {} turns, steady {:?} (bytes, blocks), first peak {} bytes, highest peak {high} bytes, after drop 0",
        passage.turns,
        baseline.unwrap(),
        first_peak.unwrap()
    );
}
