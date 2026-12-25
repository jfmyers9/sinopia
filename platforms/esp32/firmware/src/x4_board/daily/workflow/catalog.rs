use super::*;

pub(super) fn settle(reader: &mut Reader<'_>, panel: &mut Panel, board: &mut Board) {
    poll_until_idle(reader, panel, board, Duration::from_secs(15));
}

#[test]
fn empty_card_browse_confirm_restart_offline() {
    for &server in SERVERS {
        let root =
            std::env::temp_dir().join(format!("sinopia-opds-{}-{server}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let card = Card(root);
        let mut panel = Panel(0);
        let mut board = Board::open();
        let mut reader = Reader::open(&card.0, &mut board).unwrap();
        reader.start(&mut panel).unwrap();
        setup_network(&mut reader, &mut panel, &mut board, server);
        reader.step(&mut panel, CATALOG, &mut board).unwrap();
        setup_account(&mut reader, &mut panel, &mut board, server, "fixture");
        settle(&mut reader, &mut panel, &mut board);
        let feed = panel.0;
        assert!(card.0.join("Sinopia/x4opds.txt").exists());
        assert!(!card.0.join("Sinopia/x4sync.txt").exists());
        reader.step(&mut panel, tap(240, 142), &mut board).unwrap();
        assert_ne!(panel.0, feed);
        reader.step(&mut panel, SELECT, &mut board).unwrap(); // Cancel is the default.
        assert_eq!(panel.0, feed);
        assert!(!card.0.join("Sinopia/Books").exists());
        for input in [SELECT, NEXT, SELECT] {
            reader.step(&mut panel, input, &mut board).unwrap();
        }
        settle(&mut reader, &mut panel, &mut board);
        let books = card.0.join("Sinopia/Books");
        let files = fs::read_dir(&books)
            .unwrap()
            .collect::<io::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(files.len(), 1);
        let file = files[0].path();
        assert_eq!(
            fs::read(&file).unwrap(),
            include_bytes!("../../../../../../../examples/the-tide-clock.epub")
        );
        for input in [SELECT, tap(128, 646), tap(240, 130)] {
            reader.step(&mut panel, input, &mut board).unwrap();
        }
        assert!(reader.reading());
        assert_eq!(reader.app().session().path(), Some(file.as_path()));
        reader.step(&mut panel, NEXT, &mut board).unwrap();
        let shown = reader.app().session().displayed();
        assert_eq!(shown, Some(GREEN_BUOY));
        assert!(reader.step(&mut panel, Input::Sleep, &mut board).unwrap());
        drop(reader);
        drop(board);
        let mut board = Board::open();
        let mut reader = Reader::open(&card.0, &mut board).unwrap();
        reader.start(&mut panel).unwrap();
        assert_eq!(reader.app().session().displayed(), shown);
        assert!(!reader.loading());
        reader.step(&mut panel, Input::Home, &mut board).unwrap();
        assert!(!reader.loading() && board.review.catalog.is_none());
        reader.step(&mut panel, CATALOG, &mut board).unwrap();
        assert!(board.review.catalog.is_some());
        settle(&mut reader, &mut panel, &mut board);
        assert_ne!(panel.0, feed); // On device replaces EPUB.
        for input in [SELECT, tap(240, 624)] {
            // Download again.
            reader.step(&mut panel, input, &mut board).unwrap();
        }
        settle(&mut reader, &mut panel, &mut board);
        assert_eq!(fs::read_dir(&books).unwrap().count(), 1);
        assert_eq!(reader.app().session().displayed(), shown);
        reader.step(&mut panel, tap(240, 544), &mut board).unwrap(); // Open the duplicate offline.
        assert!(reader.reading() && board.review.catalog.is_none());
        assert_eq!(reader.app().session().displayed(), shown);
    }
}
