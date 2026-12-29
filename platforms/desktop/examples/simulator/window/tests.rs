use super::*;
use sinopia_core::{Display, PixelFormat};
use std::sync::mpsc::{self, Receiver};
use winit::dpi::PhysicalPosition;

#[test]
fn shortcuts_match_the_device_buttons() {
    use NamedKey::*;
    for device in [Device::X4Pro, Device::Waveshare, Device::Pw5, Device::Pw6] {
        assert_eq!(
            title(device, false).contains("C BookOrbit"),
            cfg!(feature = "networking")
        );
        let press = |key| keyboard(device, &LogicalKey::Named(key), false);
        assert_eq!(press(ArrowUp), Some(Action::Press(Key::Up)));
        assert_eq!(press(ArrowDown), Some(Action::Press(Key::Down)));
        let (left, right) = if device.is_kindle() {
            (Key::Left, Key::Right)
        } else {
            (Key::Up, Key::Down)
        };
        assert_eq!(press(ArrowLeft), Some(Action::Press(left)));
        assert_eq!(press(ArrowRight), Some(Action::Press(right)));
        assert_eq!(press(Enter), Some(Action::Press(Key::Select)));
        assert_eq!(press(Escape), Some(Action::Press(Key::Back)));
        assert_eq!(press(Tab), None);
        let letter = |c: &str| keyboard(device, &LogicalKey::Character(c.into()), false);
        for (letter_key, action) in [("S", Key::Sleep), ("w", Key::Wake)] {
            assert_eq!(
                letter(letter_key),
                (device == Device::X4Pro).then_some(Action::Press(action))
            );
        }
        for key in ["C", "c"] {
            assert_eq!(
                letter(key),
                cfg!(feature = "networking").then_some(Action::Press(Key::Connect))
            );
        }
        assert_eq!(letter("M"), Some(Action::Press(Key::Menu)));
        assert_eq!(letter("m"), Some(Action::Press(Key::Menu)));
        assert_eq!(letter("Q"), Some(Action::Quit));
        assert_eq!(letter("q"), Some(Action::Quit));
    }
}

#[test]
#[cfg(feature = "networking")]
fn fields_use_printable_native_text_instead_of_shortcuts() {
    use NamedKey::*;
    let plain = ModifiersState::empty();
    for device in [Device::X4Pro, Device::Waveshare, Device::Pw5, Device::Pw6] {
        let field_title = title(device, true);
        assert!(!field_title.contains("Q quit") && !field_title.contains("C BookOrbit"));
        for text in ["q", "Q", "M", "m", "c", "C", "S", "w", " ", "é", "密", "@"] {
            let key = LogicalKey::Character(text.into());
            assert_eq!(keyboard(device, &key, true), Some(Action::Text));
            assert_eq!(typed(&key, None, plain), text);
        }
        let space = LogicalKey::Named(Space);
        assert_eq!(keyboard(device, &space, true), Some(Action::Text));
        assert_eq!(typed(&space, None, plain), " ");
        for (name, action) in [
            (Backspace, Key::Erase),
            (Delete, Key::Erase),
            (Enter, Key::Select),
            (Escape, Key::Back),
        ] {
            assert_eq!(
                keyboard(device, &LogicalKey::Named(name), true),
                Some(Action::Press(action))
            );
        }
        for name in [ArrowUp, ArrowDown, ArrowLeft, ArrowRight] {
            let key = LogicalKey::Named(name);
            assert_eq!(keyboard(device, &key, true), keyboard(device, &key, false));
        }
    }
    let key = LogicalKey::Character("q".into());
    assert_eq!(typed(&key, Some("´q"), plain), "´q");
    assert_eq!(
        typed(
            &key,
            Some("@"),
            ModifiersState::CONTROL | ModifiersState::ALT
        ),
        "@"
    );
    for modifier in [ModifiersState::SUPER, ModifiersState::CONTROL] {
        assert_eq!(typed(&key, Some("q"), modifier), "");
    }
}

#[test]
#[cfg(feature = "networking")]
fn typing_during_a_slow_refresh_preserves_text_erase_and_submit_in_order() {
    let (tx, rx) = mpsc::channel();
    let (controls, thread) = worker::start(
        move |event| tx.send(event).is_ok(),
        |display, keys| {
            display.present(&Frame::new(1, 1, 1).unwrap())?;
            for ch in "Q M C café 試".repeat(24).chars() {
                assert_eq!(keys.next(), Some(Key::Text(ch)));
            }
            assert_eq!(keys.next(), Some(Key::Erase));
            assert_eq!(keys.next(), Some(Key::Select));
            Ok(())
        },
    )
    .unwrap();
    assert!(matches!(next(&rx), Event::Refresh(_)));
    for _ in 0..24 {
        type_text(&controls, "Q M C café 試\r\n\0\t\u{2028}\u{2029}").unwrap();
    }
    controls.press(Key::Erase, true).unwrap();
    controls.press(Key::Select, true).unwrap();
    controls.presented().unwrap();
    assert!(matches!(next(&rx), Event::Finished));
    thread.join().unwrap().unwrap();
}

#[test]
#[cfg(feature = "networking")]
fn overflow_is_an_explicit_redacted_error_and_shutdown_cancels_pending_text() {
    let (tx, rx) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let (controls, thread) = worker::start(
        move |event| tx.send(event).is_ok(),
        move |_, keys| {
            wait.recv().unwrap();
            assert_eq!(keys.next(), None);
            Ok(())
        },
    )
    .unwrap();
    let error = type_text(&controls, &"密".repeat(2048)).unwrap_err();
    assert!(error.to_string().contains("queue full"));
    assert!(!format!("{error:?}").contains('密'));
    assert!(controls.press(Key::Select, true).is_err());
    drop(controls);
    release.send(()).unwrap();
    assert!(matches!(next(&rx), Event::Finished));
    thread.join().unwrap().unwrap();
}

#[test]
fn toolbar_hit_testing_and_labels_follow_physical_pixels_on_resize() {
    use Key::*;
    let sd = &[
        Up,
        Select,
        Down,
        Back,
        Menu,
        #[cfg(feature = "networking")]
        Connect,
    ][..];
    let kindle = &[
        Left,
        Up,
        Select,
        Down,
        Right,
        Back,
        Menu,
        #[cfg(feature = "networking")]
        Connect,
    ][..];
    for (device, keys) in [
        (Device::X4Pro, sd),
        (Device::Waveshare, sd),
        (Device::Pw5, kindle),
        (Device::Pw6, kindle),
    ] {
        let mut labels = Labels::default();
        for (base, scale) in [(336, 1), (423, 1), (480, 1), (423, 2), (423, 3)] {
            let width = base * scale;
            let height = if base == 480 { 856 } else { 540 * scale };
            let size = PhysicalSize::new(width as u32, height as u32);
            let layout = Layout::new(device, size, scale as f64);
            let hit = |x, y| layout.hit(PhysicalPosition::new(x, y));
            let mut pixels = vec![0; width * height];
            layout
                .draw(&mut pixels, None, Some(Select), &mut labels)
                .unwrap();
            let top = height - 56 * scale;
            assert_eq!(hit(0.0, top as f64 - 1.0), None);
            assert_eq!(hit(-1.0, top as f64), None);
            assert_eq!(hit(width as f64, top as f64), None);
            assert_eq!(hit(0.0, height as f64), None);
            if !device.is_kindle() {
                assert_eq!(hit(width as f64 / 2.0, top as f64 + 30.0), Some(Down));
            }
            let mut left = 0;
            for (index, key) in keys.iter().enumerate() {
                let right = (left..width)
                    .find(|&x| hit(x as f64, top as f64) != Some(*key))
                    .unwrap_or(width);
                assert!(right > left);
                if !cfg!(feature = "networking") {
                    assert_eq!(right, (width * (index + 1)).div_ceil(keys.len()));
                }
                assert_eq!(hit(left as f64, top as f64), Some(*key));
                assert_eq!(hit((right - 1) as f64, (height - 1) as f64), Some(*key));
                assert!(
                    (top..height).any(|row| pixels[row * width + left..row * width + right]
                        .iter()
                        .any(|p| *p > 0x909090)),
                    "missing label for {key:?}"
                );
                left = right;
            }
            assert_eq!(left, width);
        }
    }
}

#[test]
fn resampling_preserves_gray_aspect_and_letterboxes_both_axes() {
    let mut frame = Frame::new(2, 1, 2).unwrap();
    frame.set_gray(0, 0, 0);
    frame.set_gray(1, 0, 137);
    let mut labels = Labels::default();
    // With the toolbar removed, the two drawing areas are 8x8 and 12x4.
    for (width, height, left, top) in [(8, 11, 0, 2), (12, 6, 2, 0)] {
        let size = PhysicalSize::new(width as u32, height as u32);
        let mut pixels = vec![u32::MAX; width * height];
        let layout = Layout::new(Device::Pw5, size, 1.0);
        layout
            .draw(&mut pixels, Some(&frame), None, &mut labels)
            .unwrap();
        for y in 0..height {
            for x in 0..width {
                let expected = if !(top..top + 4).contains(&y) || !(left..left + 8).contains(&x) {
                    0x191d20
                } else if x < left + 4 {
                    0
                } else {
                    0x898989
                };
                assert_eq!(pixels[y * width + x], expected);
            }
        }
    }
}

fn next(events: &Receiver<Event>) -> Event {
    events
        .recv_timeout(Duration::from_secs(3))
        .expect("worker stalled")
}

#[test]
fn delayed_frame_waits_for_presentation_and_exposes_never_ack_twice() {
    let (tx, rx) = mpsc::channel();
    let (controls, thread) = worker::start(
        move |event| tx.send(event).is_ok(),
        |panel, _| {
            let mut frame = Frame::with_format(9, 2, PixelFormat::Mono1, 4).unwrap();
            frame.set_gray(8, 1, 0);
            panel.present(&frame)?;
            frame.clear();
            panel.present(&frame)
        },
    )
    .unwrap();
    let size = PhysicalSize::new(900, 700);
    let mut frames = Frames::default();
    let now = Instant::now();
    let due = now + Duration::from_secs(1);
    for color in [0, 255] {
        let Event::Refresh(copy) = next(&rx) else {
            panic!("expected refresh")
        };
        assert_eq!(copy.pixels().len(), 4);
        frames.pending = Some(copy);
        frames.due = Some(due);
        assert_eq!(
            frames.schedule(now, true, || panic!("too soon")),
            ControlFlow::WaitUntil(due)
        );
        frames
            .redraw(size, &controls, |shown, _| {
                assert_eq!(shown.map(|f| f.gray_at(8, 1)), (color == 255).then_some(0));
                Ok(())
            })
            .unwrap();
        let mut redraw = false;
        let retry = due + Duration::from_millis(250);
        assert_eq!(
            frames.schedule(due, true, || redraw = true),
            ControlFlow::WaitUntil(retry)
        );
        assert!(redraw);
        assert_eq!(
            frames.schedule(due, true, || panic!("busy loop")),
            ControlFlow::WaitUntil(retry)
        );
        assert_eq!(
            frames.schedule(retry, false, || panic!("hidden")),
            ControlFlow::Wait
        );
        redraw = false;
        frames.schedule(retry, true, || redraw = true);
        assert!(redraw);
        frames
            .redraw(PhysicalSize::new(0, 1), &controls, |_, _| {
                panic!("minimized")
            })
            .unwrap();
        assert!(frames.pending.is_some());
        frames
            .redraw(size, &controls, |shown, _| {
                assert_eq!(shown.unwrap().gray_at(8, 1), color);
                Ok(())
            })
            .unwrap();
        assert!(frames.pending.is_none());
        assert_eq!(
            frames.schedule(retry, true, || panic!("already shown")),
            ControlFlow::Wait
        );
        // A repeated native expose should only show the same pixels.
        frames
            .redraw(size, &controls, |shown, _| {
                assert_eq!(shown.unwrap().gray_at(8, 1), color);
                Ok(())
            })
            .unwrap();
    }
    assert!(matches!(next(&rx), Event::Finished));
    thread.join().unwrap().unwrap();
}

#[test]
fn failure_never_acknowledges_the_unseen_page_and_close_unblocks_the_panel() {
    let (tx, rx) = mpsc::channel();
    let (controls, thread) = worker::start(
        move |event| tx.send(event).is_ok(),
        |panel, _| {
            let result = panel.present(&Frame::new(1, 1, 1).unwrap());
            assert_eq!(
                result.as_ref().unwrap_err().kind(),
                io::ErrorKind::BrokenPipe
            );
            result
        },
    )
    .unwrap();
    let Event::Refresh(frame) = next(&rx) else {
        panic!("expected refresh")
    };
    let mut frames = Frames {
        pending: Some(frame),
        ..Default::default()
    };
    let err = frames
        .redraw(PhysicalSize::new(3, 2), &controls, |_, _| {
            Err(io::Error::other("display"))
        })
        .unwrap_err();
    assert_eq!(err.to_string(), "display");
    assert!(frames.visible.is_none());
    drop(controls);
    assert!(matches!(next(&rx), Event::Finished));
    thread.join().unwrap().unwrap();
}

#[test]
fn shutdown_discards_buffered_keys_and_wakes_a_waiting_reader() {
    for buffered in [true, false] {
        let (tx, rx) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let (controls, thread) = worker::start(
            move |event| tx.send(event).is_ok(),
            move |_, keys| {
                wait.recv().unwrap();
                assert_eq!(keys.next(), None);
                Ok(())
            },
        )
        .unwrap();
        if buffered {
            for _ in 0..1000 {
                controls.press(Key::Select, false).unwrap();
            }
            drop(controls);
            release.send(()).unwrap();
        } else {
            release.send(()).unwrap();
            drop(controls);
        }
        assert!(matches!(next(&rx), Event::Finished));
        thread.join().unwrap().unwrap();
    }
}

#[test]
fn adapter_failure_after_key_delivery_wakes_the_event_loop() {
    let (tx, rx) = mpsc::channel();
    let (controls, thread) = worker::start(
        move |event| tx.send(event).is_ok(),
        |_, keys| {
            assert_eq!(keys.next(), Some(Key::Up));
            assert_eq!(keys.next(), Some(Key::Select));
            Err(io::Error::other("card"))
        },
    )
    .unwrap();
    controls.press(Key::Up, false).unwrap();
    controls.press(Key::Select, false).unwrap();
    assert!(matches!(next(&rx), Event::Finished));
    assert_eq!(thread.join().unwrap().unwrap_err().to_string(), "card");
}

#[test]
fn a_full_input_queue_keeps_the_first_eight_presses_and_accepts_more_after_drain() {
    let (tx, rx) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let (drained, ready) = mpsc::channel();
    let (controls, thread) = worker::start(
        move |event| tx.send(event).is_ok(),
        move |_, keys| {
            wait.recv().unwrap();
            for _ in 0..8 {
                assert_eq!(keys.next(), Some(Key::Down));
            }
            drained.send(()).unwrap();
            assert_eq!(keys.next(), Some(Key::Menu));
            Ok(())
        },
    )
    .unwrap();
    for _ in 0..8 {
        controls.press(Key::Down, false).unwrap();
    }
    controls.press(Key::Select, false).unwrap();
    release.send(()).unwrap();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    controls.press(Key::Menu, false).unwrap();
    assert!(matches!(next(&rx), Event::Finished));
    thread.join().unwrap().unwrap();
    assert!(controls.presented().is_err());
}

mod contacts;

#[test]
fn daily_has_dedicated_home_and_power() {
    for (key, input) in [
        (LogicalKey::Named(NamedKey::Home), Key::Home),
        (LogicalKey::Character("p".into()), Key::Power),
    ] {
        assert_eq!(
            keyboard(Device::X4Daily, &key, false),
            Some(Action::Press(input))
        );
        assert_eq!(keyboard(Device::X4Pro, &key, false), None);
    }
}

#[test]
fn idle_ticks_preserve_an_in_progress_contact_ticket() {
    let (tx, rx) = mpsc::channel();
    let (controls, thread) = worker::start_with_idle(
        true,
        |_| true,
        move |_, keys| {
            for _ in 0..2 {
                assert_eq!(keys.next(), Some(Key::Idle));
                tx.send(()).unwrap();
            }
            loop {
                match keys.next() {
                    Some(Key::Idle) => continue,
                    Some(Key::Select) => break,
                    other => panic!("Unexpected key {other:?}"),
                }
            }
            Ok(())
        },
    )
    .unwrap();
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let ticket = controls.ticket().unwrap();
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(controls.ticket(), Some(ticket));
    controls.press(Key::Select, false).unwrap();
    thread.join().unwrap().unwrap();
}
