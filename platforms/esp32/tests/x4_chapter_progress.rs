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
}
impl Host for Device {
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        Some((87, false))
    }
}
impl Display for Device {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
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
