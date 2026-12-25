//! Drive the real review worker, screen, request encoder, and read-back.
//! Only the station, peer, and HTTPS stream use in-memory fixtures.
use super::*;
use sinopia_esp32::waveshare::Button;

fn settle(reader: &mut Reader<'_>, panel: &mut Panel, board: &mut Board) {
    let start = Instant::now();
    while reader.loading() {
        assert!(start.elapsed() < Duration::from_secs(15));
        reader
            .step(panel, Input::Reader(Event::Poll), board)
            .unwrap();
        std::thread::yield_now();
    }
}

#[test]
fn explicit_send_requires_confirmation_and_verified_readback() {
    for (account, standard, verified) in [
        ("publish", false, true),
        ("send", true, true),
        ("uncertain", false, false),
    ] {
        let card = Card(
            std::env::temp_dir().join(format!("sinopia-publish-{account}-{}", std::process::id())),
        );
        fs::create_dir(&card.0).unwrap();
        fs::write(
            card.0.join("book.epub"),
            include_bytes!("../../../../../../../examples/the-tide-clock.epub"),
        )
        .unwrap();
        let mut panel = Panel(0);
        let mut board = Board::open();
        let mut reader = Reader::open(&card.0, &mut board).unwrap();
        reader.start(&mut panel).unwrap();
        for input in [tap(128, 646), tap(240, 130)] {
            reader.step(&mut panel, input, &mut board).unwrap();
        }
        let before = reader.app().session().displayed().unwrap();
        let page = panel.0;
        for input in [tap(240, 400), tap(360, 720)] {
            reader.step(&mut panel, input, &mut board).unwrap();
        }
        if standard {
            reader.step(&mut panel, tap(350, 590), &mut board).unwrap();
        }
        let server = if cfg!(feature = "x4-tailnet") {
            "reader"
        } else {
            "reader.example"
        };
        for (index, field) in ["demo", "password", server, account, "fixture-pass"]
            .iter()
            .enumerate()
        {
            enter(&mut reader, &mut panel, &mut board, index as u16, field);
        }
        reader.step(&mut panel, tap(364, 708), &mut board).unwrap();
        settle(&mut reader, &mut panel, &mut board);
        let next = Input::Reader(Event::Button(Button::Page(sinopia_core::Input::Next)));
        let select = Input::Reader(Event::Button(Button::Middle));
        for input in [next, next, select] {
            reader.step(&mut panel, input, &mut board).unwrap();
            assert!(!reader.loading());
        }
        reader.step(&mut panel, next, &mut board).unwrap();
        reader.step(&mut panel, select, &mut board).unwrap();
        assert!(reader.loading());
        settle(&mut reader, &mut panel, &mut board);
        let mut result = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        result.clear();
        let (title, detail) = if verified {
            ("Progress sent", "Server verified")
        } else {
            ("Send uncertain", "Check again")
        };
        draw_list(&mut result, UI_FONT, title, &[detail, "Resume reading"], 1).unwrap();
        assert_eq!(panel.0, checksum(&result), "account {account}");
        reader.step(&mut panel, select, &mut board).unwrap();
        assert!(reader.reading());
        assert_eq!(reader.app().session().displayed(), Some(before));
        assert_eq!(panel.0, page);
    }
}
