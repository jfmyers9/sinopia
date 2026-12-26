use super::*;
use crate::{
    controls::{Change, Command, ReaderScreen},
    dictionary::DictionaryOverlay,
};

#[test]
fn shifted_word_ink_hit_and_underline_agree_on_plain_and_styled_lines() {
    let style = TextStyle::new(24);
    let body = "<blockquote>Élan from the <strong>café</strong> extraordinarilylongwordthatwraps</blockquote>";
    let file = epub_bytes(body);
    let family = FontFamily::regular(FONT).with_bold(FONT);
    for (format, budget) in [(PixelFormat::Gray8, 384_000), (PixelFormat::Mono1, 48_000)] {
        let mut panel = Frame::with_format(480, 800, format, budget).unwrap();
        for mut reader in [
            TextReader::new(
                "Élan from the café extraordinarilylongwordthatwraps",
                FONT,
                &panel,
                style,
            )
            .unwrap(),
            TextReader::from_epub_with_fonts(epub_with_body(body), family, &panel, style).unwrap(),
            TextReader::from_publication_with_fonts(
                Rc::new(Publication::open(file.as_slice()).unwrap()),
                0,
                family,
                &panel,
                style,
            )
            .unwrap(),
        ] {
            let anchor = reader.position();
            let page = reader.page_range();
            let (base, lines) = reader.visible_lines();
            let line = &lines[0];
            let text = reader.source.text()[base..line.end].trim_end();
            let (width, gaps) =
                reader
                    .metrics
                    .measure_line(line, base, text, reader.source.spans());
            let original_left = reader
                .placement(line, base, text, reader.source.spans())
                .left;
            let space = reader
                .metrics
                .font
                .h_advance(reader.metrics.font.glyph_id(' '));
            let right = original_left + (width + gaps as f32 * space * 1.5 + 0.5) as usize;
            // On a very sparse line the cap should leave a ragged edge.
            assert!(right < panel.width() - 80);
            let x = (right - 8) as u16;
            let y = style.margin + 10;
            assert!(!reader.justified());
            assert_eq!(reader.page_byte_at(x, y), None);
            reader.render(&mut panel);
            let original = crc32fast::hash(panel.pixels());

            reader.set_justified(true);
            reader.render(&mut panel);
            assert_ne!(crc32fast::hash(panel.pixels()), original);
            let top = usize::from(style.margin);
            let underline = top + reader.metrics.font.height() as usize;
            assert!(
                (top..underline)
                    .any(|row| (right - 12..right).any(|col| panel.gray_at(col, row) < 255))
            );
            let mut overlay = DictionaryOverlay::default();
            assert_eq!(overlay.open_at(&reader, 440, y), Change::None);
            assert_eq!(overlay.open_at(&reader, x, y), Change::Opened);
            assert_eq!(overlay.selected_word(&reader), Some("café"));
            reader.render_selection(&mut panel, overlay.selected_range(&reader));
            assert_eq!(panel.gray_at(right - 1, underline), 0);
            assert_eq!(panel.gray_at(right - 70, underline), 255);
            reader.set_justified(false);
            reader.render(&mut panel);
            assert_eq!(crc32fast::hash(panel.pixels()), original);
            assert_eq!(reader.page_range(), page);
            assert_eq!(reader.position(), anchor);
        }
    }
}

#[test]
fn indentation_stays_fixed_and_each_word_gap_gets_one_share() {
    let panel = frame(480, 800);
    // A run of four spaces should receive only one extra advance.
    let text = "  dawn    noon dawn extraordinarilylongwordthatwraps";
    let mut reader = TextReader::new(text, FONT, &panel, TextStyle::new(24)).unwrap();
    let first = reader.page_byte_at(46, 40);
    assert_eq!(first, Some(2));
    let noon = |r: &TextReader<'_>| {
        (0..480)
            .find(|&x| r.page_byte_at(x, 40) == Some(10))
            .unwrap()
    };
    let original = noon(&reader);
    reader.set_justified(true);
    assert_eq!(noon(&reader) - original, 9);
    assert_eq!(reader.page_byte_at(46, 40), first);
    let mut overlay = DictionaryOverlay::default();
    assert_eq!(overlay.open_at(&reader, noon(&reader), 40), Change::Opened);
    assert_eq!(overlay.selected_word(&reader), Some("noon"));
}

#[test]
fn hard_breaks_last_lines_headings_and_centering_keep_their_pixels() {
    let mut panel = frame(220, 650);
    let style = TextStyle::new(20);
    let book = epub_with_body(
        "<h1>A long heading that must wrap over several lines</h1><hr/><p>Last line</p>",
    );
    let heading = TextReader::from_epub(book, FONT, &panel, style).unwrap();
    assert!(heading.visible.iter().any(|l| l.heading && l.soft_wrap));
    assert!(heading.visible.iter().any(|l| l.centered));
    let plain = TextReader::new(
        "two words\r\nthree words\nfour words\rfive words\u{2028}six words\u{2029}last line",
        FONT,
        &panel,
        style,
    )
    .unwrap();
    let fixed = TextReader::new(
        "   unbreakablelongword\nA\u{a0}B\tC\u{202f}D extraordinarilylongwordthatwraps",
        FONT,
        &panel,
        style,
    )
    .unwrap();
    for mut reader in [plain, heading, fixed] {
        reader.render(&mut panel);
        let original = crc32fast::hash(panel.pixels());
        reader.set_justified(true);
        reader.render(&mut panel);
        assert_eq!(crc32fast::hash(panel.pixels()), original);
    }
}

#[test]
fn streamed_page_edge_stays_justified_without_extending_the_index() {
    let file = epub_bytes(&"blue <em>waves</em> ".repeat(700));
    let mut panel = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
    let mut reader = TextReader::from_publication_with_fonts(
        Rc::new(Publication::open(file.as_slice()).unwrap()),
        0,
        FontFamily::regular(FONT).with_synthetic_styles(),
        &panel,
        TextStyle::new(24),
    )
    .unwrap();
    assert!(reader.try_turn(Input::Next).unwrap());
    let page = reader.page_range();
    let indexed = reader.indexed_pages();
    let line = reader.visible_lines().1.last().unwrap();
    let y = (line.top + reader.metrics.margin + 8) as u16;
    assert_eq!(reader.page_byte_at(445, y), None);
    reader.set_justified(true);
    reader.render(&mut panel);
    let mut overlay = DictionaryOverlay::default();
    assert_eq!(overlay.open_at(&reader, 445, y), Change::Opened);
    assert_eq!(
        overlay.selected_word(&reader),
        reader.page_text().split_whitespace().next_back()
    );
    assert_eq!(reader.indexed_pages(), indexed);
    assert_eq!(reader.page_range(), page);
    assert!(reader.try_turn(Input::Next).unwrap());
    assert_eq!(reader.page_range().start, page.end);
    assert!(reader.try_turn(Input::Previous).unwrap());
    assert_eq!(reader.page_range(), page);
    assert!(reader.justified());
}

#[test]
fn screen_keeps_alignment_through_chapters_settings_resize_and_restore() {
    let book = Rc::new(
        Publication::open(include_bytes!("../../../tests/fixtures/the-tide-clock.epub").as_slice())
            .unwrap(),
    );
    let panel = frame(480, 800);
    let reader = TextReader::from_publication(book, 0, FONT, &panel, TextStyle::new(24)).unwrap();
    let mut screen = ReaderScreen::new(reader, FONT, 24);
    let original = screen.anchor();
    screen.set_justified(true);
    assert!(screen.jump_to_chapter(1).unwrap());
    assert!(screen.reader().justified());
    let mut anchor = screen.anchor();
    anchor.byte_offset += 1;
    assert!(screen.restore(anchor).unwrap());
    screen.handle(Command::Menu, &panel).unwrap();
    screen.handle(Command::Right, &panel).unwrap();
    assert_eq!(
        screen.handle(Command::Select, &panel).unwrap(),
        Change::Reflow
    );
    assert!(screen.reader().justified());
    assert!(screen.resize(&frame(800, 480), 110).unwrap());
    assert_eq!(screen.anchor(), anchor);
    assert!(screen.reader().justified());
    assert!(screen.restore(original).unwrap());
    assert!(screen.reader().justified());
    screen.set_justified(false);
    assert!(!screen.reader().justified());
    assert_eq!(screen.anchor(), original);
}
