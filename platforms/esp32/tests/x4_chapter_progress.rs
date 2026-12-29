//! Reproducible daily reader timings, no hardware, network or personal books.
#![cfg(all(feature = "sdcard", not(target_os = "espidf")))]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;
use sinopia_core::{Display, Frame, Input as Page};
use sinopia_esp32::{
    checksum,
    waveshare::Button,
    x4::{
        Event,
        daily::{Host, Input, Reader},
    },
};
use std::{io, process::Command, time::Instant};

#[derive(Default)]
struct Device {
    frames: usize,
    pixels: u32,
    presented: Option<Instant>,
    deny_frame: bool,
    low_memory: bool,
    fail_display: bool,
}
impl Host for Device {
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn prerender_memory_available(&self) -> bool {
        !self.low_memory
    }
    fn check_frame(&self, _: &[u8]) -> io::Result<()> {
        if self.deny_frame {
            return Err(io::Error::other("frame outside PSRAM"));
        }
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        Some((87, false))
    }
}
impl Display for Device {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.presented = Some(Instant::now());
        if self.fail_display {
            return Err(io::Error::other("panel unavailable"));
        }
        self.frames += 1;
        self.pixels = checksum(frame);
        Ok(())
    }
}
const SELECT: Input = Input::Reader(Event::Button(Button::Middle));
const NEXT: Input = Input::Reader(Event::Button(Button::Page(Page::Next)));

fn fixture(repeats: usize) -> card::Card {
    let card = card::Card::new();
    let status = Command::new("python3")
        .args([
            "-c",
            r#"
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as src, zipfile.ZipFile(sys.argv[2], 'w') as dst:
    for info in src.infolist():
        data=src.read(info)
        if info.filename.startswith('OPS/text/part '):
            n=int(info.filename.split(' ')[1][0])
            body=data[data.index(b'<p>'):data.index(b'</p>')+4]
            count=[15, int(sys.argv[3]), 35][n-1]
            data=data[:data.index(b'<p>')]+body*count+b'</body></html>'
        dst.writestr(info,data)
"#,
            "../../examples/the-tide-clock.epub",
        ])
        .arg(card.0.join("test.epub"))
        .arg(repeats.to_string())
        .status()
        .unwrap();
    assert!(status.success());
    card
}
fn send(reader: &mut Reader<'_>, panel: &mut Device, host: &mut Device, input: Input) {
    assert!(!reader.step(panel, input, host).unwrap());
}
#[test]
#[ignore = "release-mode latency benchmark"]
fn measure_chapters() {
    for repeats in [150, 840] {
        for trial in 0..11 {
            let card = fixture(repeats);
            let mut host = Device::default();
            let mut panel = Device::default();
            let mut open = 0;
            let mut enter = 0;
            let mut turns = [0; 12];
            let mut idle = 0u128;
            let mut count = None;
            let mut slowest = 0;
            let mut slices = 0;
            let mut scan_peak = 0;
            let mem = allocation_counter::measure(|| {
                let mut r = Reader::open(&card.0, &mut host).unwrap();
                r.start(&mut panel).unwrap();
                send(&mut r, &mut panel, &mut host, SELECT);
                let start = Instant::now();
                send(&mut r, &mut panel, &mut host, SELECT);
                open = start.elapsed().as_micros();
                assert!(r.reading());
                while r.app().session().reader().chapter_index() == Some(0) {
                    let t = Instant::now();
                    send(&mut r, &mut panel, &mut host, NEXT);
                    enter = t.elapsed().as_micros();
                    assert!(panel.frames < 60);
                }
                let before = panel.frames;
                let scan = allocation_counter::measure(|| {
                    loop {
                        let t = Instant::now();
                        let more = r.idle_chapter();
                        let cost = t.elapsed().as_micros();
                        idle += cost;
                        slowest = slowest.max(cost);
                        slices += 1;
                        assert!(slices < 4096);
                        if !more {
                            break;
                        }
                    }
                });
                scan_peak = scan.bytes_max;
                assert_eq!(before, panel.frames);
                for turn in &mut turns {
                    let t = Instant::now();
                    send(&mut r, &mut panel, &mut host, NEXT);
                    *turn = t.elapsed().as_micros();
                }
                let book = r.app().session().reader();
                assert_eq!(book.chapter_index(), Some(1));
                assert_eq!(book.progress().page, 13);
                count = book.progress().chapter_pages;
                std::hint::black_box(panel.pixels);
                assert!(count.is_some());
            });
            println!("SCAN {repeats} {trial} {slices} {slowest} {scan_peak}");
            println!(
                "BENCH {repeats} {trial} {open} {enter} {} {idle} {} {turns:?}",
                mem.bytes_max,
                count.unwrap_or(0)
            );
        }
    }
}

#[test]
fn idle_count_uses_bounded_heap_and_preserves_the_page_save_and_turn_count() {
    let card = fixture(840);
    let mut host = Device::default();
    let mut panel = Device::default();
    let mut r = Reader::open(&card.0, &mut host).unwrap();
    r.start(&mut panel).unwrap();
    assert!(!r.idle_chapter());
    for key in [SELECT, SELECT] {
        send(&mut r, &mut panel, &mut host, key);
    }
    let mut marks = Vec::new();
    r.app()
        .session()
        .reader()
        .chapter_boundaries(|_, value| marks.push(24 + ((432 * usize::from(value) + 500) / 1000)));
    assert_eq!(marks.len(), 4);
    assert_eq!(r.app().frame().gray_at(marks[0], 752), 0);
    assert_eq!(r.app().frame().gray_at(marks[1], 752), 0);
    assert_eq!(r.app().frame().gray_at(marks[2], 752), 255);
    assert_eq!(r.app().frame().gray_at(marks[2], 755), 0);
    while r.app().session().reader().chapter_index() == Some(0) {
        send(&mut r, &mut panel, &mut host, NEXT);
        assert!(panel.frames < 60);
    }
    assert_eq!(r.app().frame().gray_at(marks[2], 752), 0);
    assert!(
        r.app()
            .session()
            .reader()
            .estimated_chapter_percent()
            .is_some()
    );
    send(&mut r, &mut panel, &mut host, NEXT);
    let anchor = r.app().session().displayed();
    let turns = r.app().session().tools().totals().turns;
    let save = card.0.join(format!(
        "Sinopia/{}.position",
        r.app().session().reader().book_id()
    ));
    let state = std::fs::read(&save).unwrap();
    let before = r.app().frame().pixels().to_vec();
    let frames = panel.frames;
    let heap = allocation_counter::measure(|| {
        let mut ticks = 0;
        while r.idle_chapter() {
            ticks += 1;
            assert!(ticks < 512);
        }
        assert!(ticks > 64);
    });
    assert!(heap.bytes_max < 128 * 1024);
    let book = r.app().session().reader();
    assert_eq!(book.progress().chapter_pages, Some(81));
    assert_eq!(book.estimated_chapter_percent(), None);
    assert_eq!(r.app().session().displayed(), anchor);
    assert_eq!(r.app().session().tools().totals().turns, turns);
    assert_eq!(std::fs::read(&save).unwrap(), state);
    assert_eq!(panel.frames, frames);
    assert_eq!(r.app().frame().pixels(), before);
    send(&mut r, &mut panel, &mut host, NEXT);
    send(
        &mut r,
        &mut panel,
        &mut host,
        Input::Reader(Event::Button(Button::Page(Page::Previous))),
    );
    let after = r.app().frame();
    let body = after.stride() * 752;
    assert_eq!(r.app().session().displayed(), anchor);
    assert_eq!(before[..body], after.pixels()[..body]);
    assert_ne!(before[body..], after.pixels()[body..]);
}

/// Time page painting independently of layout, SD saves and frame transfer.
/// Include both controller planes, excluding SPI and panel waits.
#[test]
#[ignore = "release-mode page turn breakdown"]
fn measure_turn_stages() {
    use sinopia_core::{PixelFormat, View};
    use sinopia_esp32::x4::panel::scan_qy;
    let card = fixture(840);
    let mut host = Device::default();
    let mut panel = Device::default();
    let mut reader = Reader::open(&card.0, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    for key in [SELECT, SELECT] {
        send(&mut reader, &mut panel, &mut host, key);
    }
    let mut page = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
    for i in 0..48 {
        let start = Instant::now();
        send(&mut reader, &mut panel, &mut host, NEXT);
        let step = start.elapsed().as_micros();
        let book = reader.app().session().reader();
        let start = Instant::now();
        book.render(&mut page);
        let paint = start.elapsed().as_micros();
        let mem = allocation_counter::measure(|| book.render(&mut page));
        let start = Instant::now();
        for _ in 0..2 {
            scan_qy::<()>(&page, |_, bytes| {
                std::hint::black_box(bytes);
                Ok(())
            })
            .unwrap();
        }
        let scan = start.elapsed().as_micros();
        println!(
            "STAGES {i} {step} {paint} {scan} {} {} {} {}",
            mem.count_total,
            mem.bytes_max,
            checksum(&page),
            panel.pixels
        );
    }
}

fn second_chapter<'a>(card: &'a card::Card, host: &mut Device, panel: &mut Device) -> Reader<'a> {
    let mut r = Reader::open(&card.0, host).unwrap();
    r.start(panel).unwrap();
    for key in [SELECT, SELECT] {
        send(&mut r, panel, host, key);
    }
    while r.app().session().reader().chapter_index() == Some(0) {
        send(&mut r, panel, host, NEXT);
        assert!(panel.frames < 60);
    }
    assert_eq!(r.app().session().reader().chapter_index(), Some(1));
    r
}

// Capture the first call to present, before even the simulator's checksum.
// Compare both modes after identical chapter indexing on fresh cards.
#[test]
#[ignore = "release-mode matched foreground and idle latency"]
fn measure_prerender() {
    for repeats in [150, 840] {
        for trial in 0..11 {
            let mut expected = Vec::new();
            for prepare in [trial % 2 == 0, trial % 2 != 0] {
                let card = fixture(repeats);
                let mut host = Device::default();
                let mut panel = Device::default();
                let mut r = second_chapter(&card, &mut host, &mut panel);
                while r.idle_chapter() {}
                let mut observed = Vec::new();
                for turn in 0..12 {
                    let mut idle_us = 0;
                    let mut ticks = 0;
                    let mut slowest = 0;
                    let mut peak = 0;
                    if prepare {
                        let mem = allocation_counter::measure(|| {
                            loop {
                                let t = Instant::now();
                                let more = r.idle(&host);
                                let cost = t.elapsed().as_micros();
                                idle_us += cost;
                                slowest = slowest.max(cost);
                                ticks += 1;
                                assert!(ticks < 64);
                                if !more {
                                    break;
                                }
                            }
                        });
                        peak = mem.bytes_max;
                        assert!(r.app().session().screen().next_ready());
                    }
                    let frames = panel.frames;
                    let t = Instant::now();
                    send(&mut r, &mut panel, &mut host, NEXT);
                    let total = t.elapsed().as_micros();
                    let front = (panel.presented.unwrap() - t).as_micros();
                    assert_eq!(panel.frames, frames + 1);
                    let session = r.app().session();
                    assert_eq!(session.reader().progress().page, turn + 2);
                    observed.push((
                        panel.pixels,
                        session.displayed(),
                        session.tools().totals().turns,
                    ));
                    println!(
                        "AHEAD {repeats} {trial} {turn} {prepare} {front} {total} {idle_us} {slowest} {ticks} {peak} {}",
                        panel.pixels
                    );
                }
                if expected.is_empty() {
                    expected = observed;
                } else {
                    assert_eq!(observed, expected);
                }
            }
        }
    }
}

#[test]
fn prerender_is_invisible_until_present_and_does_not_acknowledge_a_failed_panel() {
    let card = fixture(840);
    let mut host = Device::default();
    let mut panel = Device::default();
    let mut r = second_chapter(&card, &mut host, &mut panel);
    let session = r.app().session();
    let pos = session.displayed();
    let turns = session.tools().totals().turns;
    let path = card
        .0
        .join(format!("Sinopia/{}.position", session.reader().book_id()));
    let save = std::fs::read(&path).unwrap();
    let before = r.app().frame().pixels().to_vec();
    let frames = panel.frames;
    let heap = allocation_counter::measure(|| {
        for _ in 0..32 {
            r.idle(&host);
            if r.app().session().screen().next_ready() {
                break;
            }
        }
    });
    assert!(heap.bytes_max < 192 * 1024);
    let session = r.app().session();
    assert!(session.screen().next_ready());
    assert_eq!(session.displayed(), pos);
    assert_eq!(session.screen().anchor(), pos.unwrap());
    assert_eq!(session.reader().progress().page, 1);
    assert_eq!(session.tools().totals().turns, turns);
    assert_eq!(r.app().frame().pixels(), before);
    assert_eq!(panel.frames, frames);
    assert_eq!(std::fs::read(&path).unwrap(), save);
    panel.fail_display = true;
    assert!(r.step(&mut panel, NEXT, &mut host).is_err());
    assert_eq!(r.app().session().displayed(), pos);
    assert_eq!(r.app().session().tools().totals().turns, turns);
    assert_eq!(std::fs::read(path).unwrap(), save);
    assert!(!r.app().session().screen().next_ready());
}

#[test]
fn interrupted_and_refused_frames_fall_back_and_previous_discards_a_ready_page() {
    let mut expected = Vec::new();
    for (ticks, deny, low) in [
        (0, false, false),
        (1, false, false),
        (3, false, false),
        (32, true, false),
        (32, false, true),
        (32, false, false),
    ] {
        let card = fixture(150);
        let mut host = Device::default();
        let mut panel = Device::default();
        let mut r = second_chapter(&card, &mut host, &mut panel);
        while r.idle_chapter() {}
        host.deny_frame = deny;
        host.low_memory = low;
        let mut observed = Vec::new();
        for key in [
            NEXT,
            NEXT,
            Input::Reader(Event::Button(Button::Page(Page::Previous))),
            NEXT,
        ] {
            let old = r.app().frame().pixels().as_ptr();
            for _ in 0..ticks {
                if !r.idle(&host) {
                    break;
                }
            }
            let ready = r.app().session().screen().next_ready();
            assert_eq!(ready, ticks == 32 && !deny && !low);
            send(&mut r, &mut panel, &mut host, key);
            assert!(!r.app().session().screen().next_ready());
            // Only a complete hit swaps the verified PSRAM buffer into place.
            assert_eq!(
                old != r.app().frame().pixels().as_ptr(),
                ready && key == NEXT
            );
            let session = r.app().session();
            let save = card
                .0
                .join(format!("Sinopia/{}.position", session.reader().book_id()));
            observed.push((
                r.app().frame().pixels().to_vec(),
                session.displayed(),
                std::fs::read(save).unwrap(),
                session.tools().totals().turns,
            ));
        }
        if expected.is_empty() {
            expected = observed;
        } else {
            assert!(observed == expected);
        }
    }
}

#[test]
fn staged_position_is_hidden_until_success_and_abandoned_on_failed_refresh() {
    use sinopia_core::ProgressStore;
    use sinopia_storage::FileProgressStore;
    struct BusyPanel<'a> {
        path: &'a std::path::Path,
        committed: Vec<u8>,
        reject: bool,
        staged: Vec<u8>,
    }
    impl Display for BusyPanel<'_> {
        type Error = io::Error;
        fn present(&mut self, _: &Frame) -> io::Result<()> {
            panic!("daily turns should offer work to the display")
        }
        fn present_with_work(&mut self, _: &Frame, work: &mut dyn FnMut()) -> io::Result<()> {
            work();
            self.staged = std::fs::read(self.path.with_extension("new"))?;
            assert_ne!(self.staged, self.committed);
            assert_eq!(std::fs::read(self.path)?, self.committed);
            if self.reject {
                return Err(io::Error::other("sync failed"));
            }
            Ok(())
        }
    }
    for reject in [true, false] {
        let card = fixture(150);
        let mut host = Device::default();
        let mut panel = Device::default();
        let mut reader = second_chapter(&card, &mut host, &mut panel);
        let session = reader.app().session();
        let book = session.reader().book_id();
        let old = session.displayed();
        let turns = session.tools().totals().turns;
        let root = card.0.join("Sinopia");
        let path = root.join(format!("{book}.position"));
        let mut busy = BusyPanel {
            path: &path,
            committed: std::fs::read(&path).unwrap(),
            reject,
            staged: vec![],
        };
        assert_eq!(reader.step(&mut busy, NEXT, &mut host).is_err(), reject);
        assert!(!busy.staged.is_empty());
        let session = reader.app().session();
        assert_eq!(session.tools().totals().turns, turns + u64::from(!reject));
        assert_eq!(session.displayed() == old, reject);
        assert_eq!(
            FileProgressStore::on_fat(root).load(book).unwrap(),
            session.displayed()
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            if reject { busy.committed } else { busy.staged }
        );
    }
}
