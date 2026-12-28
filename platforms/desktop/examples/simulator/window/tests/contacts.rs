use super::*;
use pointer::Pointer;
use sinopia_core::touch::{Direction, Gesture::*};
use winit::event::{ElementState::*, TouchPhase::*};

fn point(x: f64, y: f64) -> PhysicalPosition<f64> {
    PhysicalPosition::new(x, y)
}

fn portrait() -> (Layout, Frame) {
    (
        Layout::new(Device::X4Pro, PhysicalSize::new(480, 856), 1.0),
        Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap(),
    )
}

#[test]
fn hit_coordinates_sample_the_presented_pixel_on_all_profiles() {
    for (device, w, h, format) in [
        (Device::X4Pro, 480, 800, PixelFormat::Mono1),
        (Device::Waveshare, 800, 480, PixelFormat::Mono1),
        (Device::Pw5, 1236, 1648, PixelFormat::Gray8),
        (Device::Pw6, 1264, 1680, PixelFormat::Gray8),
    ] {
        let mut frame = Frame::with_format(w, h, format, 2_123_520).unwrap();
        for y in 0..frame.height() {
            for x in 0..frame.width() {
                frame.set_gray(x, y, (x * 71 + y * 37) as u8);
            }
        }
        let mut labels = Labels::default();
        for (width, height, scale, bar) in [(513, 977, 1.25, 70), (1201, 692, 2.0, 112)] {
            let size = PhysicalSize::new(width as u32, height as u32);
            let layout = Layout::new(device, size, scale);
            let view = layout.viewport(&frame);
            let mut pixels = vec![0; width * height];
            layout
                .draw(&mut pixels, Some(&frame), None, &mut labels)
                .unwrap();
            for y in 0..height - bar {
                for x in 0..width {
                    let hit = view.pixel(point(x as f64 + 0.99, y as f64 + 0.5));
                    let color = hit.map_or(0x191d20, |(x, y)| {
                        u32::from(frame.gray_at(x.into(), y.into())) * 0x010101
                    });
                    assert_eq!(pixels[y * width + x], color, "{device:?} ({x},{y})");
                }
            }
            for p in [
                point(-0.1, 5.),
                point(0., -0.1),
                point(width as f64, 5.),
                point(1., (height - bar) as f64),
                point(f64::NAN, 0.),
                point(0., f64::INFINITY),
            ] {
                assert_eq!(view.pixel(p), None);
            }
        }
    }
}

#[test]
fn daily_drag_keeps_portrait_endpoints_and_rejects_a_stale_release() {
    let layout = Layout::new(Device::X4Daily, PhysicalSize::new(480, 856), 1.0);
    let (_, frame) = portrait();
    let mut p = Pointer::default();
    p.presented(layout, Some(&frame));
    let now = Instant::now();
    for ticket in [1, 2] {
        p.cursor(Some(point(170., 65.)));
        assert_eq!(p.mouse(Pressed, Some(1), now), None);
        p.cursor(Some(point(204., 97.)));
        assert_eq!(
            p.mouse(Released, Some(ticket), now),
            (ticket == 1).then_some(Key::Drag((170, 65), (204, 97)))
        );
    }
}

#[test]
fn daily_home_distinguishes_holds_at_release() {
    let layout = Layout::new(Device::X4Daily, PhysicalSize::new(480, 856), 1.0);
    let (_, frame) = portrait();
    let mut p = Pointer::default();
    p.presented(layout, Some(&frame));
    let start = Instant::now();
    p.cursor(Some(point(385., 830.)));
    for (ms, key) in [(799, Key::Home), (800, Key::HoldHome)] {
        assert_eq!(p.mouse(Pressed, Some(1), start), None);
        assert_eq!(
            p.mouse(Released, Some(1), start + Duration::from_millis(ms)),
            Some(key)
        );
    }
}

#[test]
fn press_release_holds_and_swipes_share_reader_coordinates() {
    let (layout, frame) = portrait();
    let mut p = Pointer::default();
    let now = Instant::now();
    let at = point(240.75, 322.5);
    p.cursor(Some(at));
    assert_eq!(p.mouse(Pressed, Some(1), now), None);
    p.presented(layout, Some(&frame));
    assert_eq!(p.mouse(Released, Some(1), now), None); // pressed before first frame
    for (ms, gesture) in [(499, Tap(240, 322)), (500, Hold(240, 322))] {
        p.cursor(Some(at));
        assert_eq!(p.mouse(Pressed, Some(1), now), None);
        p.presented(layout, Some(&frame)); // expose
        p.cursor(Some(point(241., 323.)));
        assert_eq!(
            p.mouse(Released, Some(1), now + Duration::from_millis(ms)),
            Some(Key::Touch(gesture))
        );
        assert_eq!(p.mouse(Released, Some(1), now), None);
    }
    let now = now + Duration::from_secs(2);
    assert_eq!(p.touch(7, Started, at, Some(3), now), None);
    assert_eq!(p.touch(7, Moved, point(210., 322.), Some(3), now), None);
    assert_eq!(
        p.touch(7, Ended, point(100., 321.), Some(3), now),
        Some(Key::Touch(Swipe(Direction::Left)))
    );
    assert_eq!(p.touch(7, Ended, at, Some(3), now), None);
}

#[test]
fn gutters_drift_escape_and_layout_changes_cancel_a_contact() {
    let (_, frame) = portrait();
    let layout = Layout::new(Device::X4Pro, PhysicalSize::new(600, 856), 1.);
    let mut p = Pointer::default();
    p.presented(layout, Some(&frame));
    let now = Instant::now();
    let at = point(100., 200.);
    let gutter = point(59.9, 200.);
    let toolbar = point(300., 830.);
    for (start, via, end) in [
        (gutter, Some(at), at),
        (at, Some(gutter), at),
        (at, None, at),
        (at, Some(point(300., 200.)), at),
        (at, Some(at), point(125., 200.)),
        (at, Some(at), point(201., 310.)),
        (at, Some(toolbar), at),
        (toolbar, Some(at), toolbar),
        (toolbar, Some(point(330., 830.)), toolbar),
        (toolbar, Some(toolbar), point(330., 830.)),
        (toolbar, Some(toolbar), point(10., 830.)),
    ] {
        p.cursor(Some(start));
        assert_eq!(p.mouse(Pressed, Some(1), now), None);
        p.cursor(via);
        p.cursor(Some(end));
        assert_eq!(p.mouse(Released, Some(1), now), None);
    }
    for cancel in [
        Pointer::focus_lost,
        Pointer::invalidate,
        |p: &mut Pointer| p.check_layout(portrait().0),
    ] {
        p.cursor(Some(at));
        assert_eq!(p.mouse(Pressed, Some(1), now), None);
        cancel(&mut p);
        p.presented(layout, Some(&frame));
        p.cursor(Some(at));
        assert_eq!(p.mouse(Released, Some(1), now), None);
    }
}

#[test]
fn cancelled_duplicate_and_multifinger_sequences_never_confirm() {
    let (layout, frame) = portrait();
    let mut p = Pointer::default();
    p.presented(layout, Some(&frame));
    let now = Instant::now();
    let at = point(240., 830.);
    for sequence in [
        &[(1, Started), (1, Cancelled), (1, Ended)][..],
        &[(1, Started), (1, Started), (1, Ended)],
        &[(1, Started), (2, Started), (1, Ended), (2, Ended)],
        &[(1, Started), (2, Started), (2, Cancelled), (1, Ended)],
    ] {
        for &(id, phase) in sequence {
            assert_eq!(p.touch(id, phase, at, Some(1), now), None);
        }
    }
    assert_eq!(p.touch(1, Started, at, Some(1), now), None);
    p.cursor(Some(at));
    assert_eq!(p.mouse(Pressed, Some(1), now), None);
    assert_eq!(p.touch(1, Ended, at, Some(1), now), Some(Key::Down));
    p.invalidate();
    p.presented(layout, Some(&frame));
    let late = now + Duration::from_millis(300);
    for state in [Released, Pressed, Released] {
        assert_eq!(p.mouse(state, Some(3), late), None);
    }
    let later = now + Duration::from_secs(1);
    assert_eq!(p.mouse(Pressed, Some(3), later), None);
    assert_eq!(p.mouse(Released, Some(3), later), Some(Key::Down));
    p.invalidate();
    p.presented(layout, Some(&frame));
    assert_eq!(p.touch(7, Started, at, Some(5), later), None);
    assert_eq!(p.touch(7, Ended, at, Some(5), later), None);
    #[cfg(feature = "networking")]
    {
        let later = later + Duration::from_secs(1);
        p.cursor(Some(point(440., 830.)));
        assert_eq!(p.mouse(Pressed, Some(5), later), None);
        assert_eq!(p.mouse(Released, Some(5), later), Some(Key::Connect));
    }
}

fn wait_for_input(controls: &Controls) -> usize {
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(ticket) = controls.ticket() {
            return ticket;
        }
        assert!(Instant::now() < until, "adapter never asked for input");
        std::thread::yield_now();
    }
}

#[test]
fn gestures_cannot_span_an_input_request_or_queue_during_a_refresh() {
    let (tx, rx) = mpsc::channel();
    let (busy, processing) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    let tap = Key::Touch(Tap(10, 20));
    let (controls, thread) = worker::start(
        move |event| tx.send(event).is_ok(),
        move |panel, keys| {
            let (_, frame) = portrait();
            panel.present(&frame)?;
            assert_eq!(keys.next(), Some(Key::Up)); // ignored, no redraw
            assert_eq!(keys.next(), Some(tap));
            busy.send(()).unwrap();
            wait.recv().unwrap();
            panel.present(&frame)?;
            assert_eq!(keys.next(), Some(Key::Down));
            Ok(())
        },
    )
    .unwrap();
    let Event::Refresh(frame) = next(&rx) else {
        panic!("expected initial frame")
    };
    assert_eq!(controls.ticket(), None);
    let mut p = Pointer::default();
    let now = Instant::now();
    let layout = portrait().0;
    p.presented(layout, Some(&frame));
    controls.presented().unwrap();
    let first = wait_for_input(&controls);
    p.cursor(Some(point(10., 20.)));
    assert_eq!(p.mouse(Pressed, Some(first), now), None);
    controls.press(Key::Up, false).unwrap();
    assert_ne!(first, wait_for_input(&controls));
    assert_eq!(p.mouse(Released, controls.ticket(), now), None);
    assert_eq!(p.mouse(Pressed, controls.ticket(), now), None);
    let key = p.mouse(Released, controls.ticket(), now).unwrap();
    controls.press(key, false).unwrap();
    assert_eq!(controls.ticket(), None);
    processing.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(controls.ticket(), None);
    assert_eq!(p.mouse(Pressed, controls.ticket(), now), None);
    resume.send(()).unwrap();
    let Event::Refresh(frame) = next(&rx) else {
        panic!("expected redraw")
    };
    assert_eq!(controls.ticket(), None);
    p.invalidate();
    p.presented(layout, Some(&frame));
    controls.presented().unwrap();
    wait_for_input(&controls);
    assert_eq!(p.mouse(Released, controls.ticket(), now), None);
    p.cursor(Some(point(240., 830.)));
    assert_eq!(p.mouse(Pressed, controls.ticket(), now), None);
    controls
        .press(p.mouse(Released, controls.ticket(), now).unwrap(), false)
        .unwrap();
    assert!(matches!(next(&rx), Event::Finished));
    thread.join().unwrap().unwrap();
}
