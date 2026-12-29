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
            assert_eq!(gaps, 3);
            let right = original_left + reader.metrics.line_width(line.blockquote) as usize;
            assert!(original_left + (width as usize) < right - 80);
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
            assert_eq!(overlay.open_at(&reader, right as u16, y), Change::None);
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
    let line = &reader.visible[0];
    let (ink, gaps) = reader
        .metrics
        .measure_line(line, 0, text[..line.end].trim_end(), &[]);
    assert_eq!(gaps, 2);
    let share = (reader.metrics.width - ink) / 2.;
    assert!((f32::from(noon(&reader) - original) - share).abs() < 1.);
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
    let heading = TextReader::from_epub(book, FONT, &panel, style)
        .unwrap()
        .with_layout(LayoutOptions {
            hyphenate: true,
            ..Default::default()
        })
        .unwrap();
    assert!(heading.visible.iter().all(|l| l.ending != Ending::Hyphen));
    assert!(
        heading
            .visible
            .iter()
            .any(|l| l.heading && l.ending != Ending::Fixed)
    );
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

#[test]
fn language_from_the_package_governs_eager_and_streamed_reflow() {
    use crate::hyphenation::Language;
    let panel = frame(240, 480);
    let style = TextStyle::new(20);
    let mut keys = Vec::new();
    for (tag, language) in [
        ("en-US", Language::American),
        ("en-gb", Language::British),
        ("es", Language::Spanish),
        ("fr", Language::French),
        ("it", Language::Other),
    ] {
        let metadata = alloc::format!(
            "<metadata><language>{tag}</language><language>en</language></metadata>"
        );
        let bytes = tagged_epub_bytes("<p>automatic hyphenation</p>", &metadata);
        let eager =
            TextReader::from_epub(Rc::new(Epub::load(&bytes).unwrap()), FONT, &panel, style)
                .unwrap();
        let streamed = TextReader::from_publication(
            Rc::new(Publication::open(bytes.as_slice()).unwrap()),
            0,
            FONT,
            &panel,
            style,
        )
        .unwrap();
        for r in [eager, streamed] {
            let mut r = r
                .with_layout(LayoutOptions {
                    hyphenate: true,
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(r.metrics.language, language);
            r.set_justified(true);
            let here = r.position();
            assert!(r.try_restyle(FONT, TextStyle::new(26)).unwrap());
            assert_eq!(r.metrics.language, language);
            assert_eq!(r.position(), here);
            assert!(r.justified());
            if r.publication().is_some() {
                assert!(!keys.contains(&r.metrics.index_key()));
                keys.push(r.metrics.index_key());
            }
        }
    }
}

#[test]
fn balancing_moves_whole_words_only_and_survives_turns_and_alignment_changes() {
    let body = "<p>By the time they reached the lighthouse the fog had lifted. She could see the narrow channel and, beyond it, the unmistakable silhouette of the island.</p>";
    let file = epub_bytes(&body.repeat(20));
    let mut panel = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
    let style = TextStyle::new(28);
    let mut r = TextReader::from_publication(
        Rc::new(Publication::open(file.as_slice()).unwrap()),
        0,
        FONT,
        &panel,
        style,
    )
    .unwrap();
    let page = r.page_range();
    let initial = r.position();
    let original = r
        .visible_lines()
        .1
        .iter()
        .map(|l| l.end)
        .collect::<Vec<_>>();
    r.set_justified(true);
    let mut from = 0;
    let mut shifted = false;
    for line in r.visible_lines().1 {
        let text = r.page_text()[from..line.end].trim_end();
        let place = r.placement(line, from, text, &[]);
        let (width, gaps) = r.metrics.measure_line(line, from, text, &[]);
        if line.ending == Ending::Fixed {
            assert_eq!(place.extra, 0.);
        } else if gaps > 0 {
            assert!((width + gaps as f32 * place.extra - r.metrics.width).abs() < 0.01);
        }
        if line.shift != 0 {
            shifted = true;
            assert!(r.page_text()[..line.end].ends_with(' '));
            let next_y = line.top + usize::from(style.margin) + 48;
            assert_eq!(
                r.page_byte_at(style.margin + 2, next_y as u16),
                Some(line.end)
            );
        }
        from = line.end;
    }
    assert!(shifted);
    assert_eq!((r.page_range(), r.position()), (page, initial));
    r.render(&mut panel);
    let expected = panel.pixels().to_vec();
    assert!(r.try_turn(Input::Next).unwrap());
    assert!(r.try_turn(Input::Previous).unwrap());
    r.render(&mut panel);
    assert_eq!(panel.pixels(), expected);
    r.set_justified(false);
    assert!(r.visible_lines().1.iter().map(|l| l.end).eq(original));
}

#[test]
fn monochrome_ink_reuse_matches_uncached_pages_across_sizes_styles_and_selections() {
    let make = || Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
    let mut actual = make();
    let mut reference = make();
    let body = "<h1>Élan</h1><p>Élan away, away. A<sup>A</sup>A<sub>A</sub>A. \
        <strong>Again</strong> <em>Again</em> Again. Words fit on the line and wrap.</p>"
        .repeat(3);
    for size in [12, 23, 32, 47, 64] {
        let style = TextStyle::new(size);
        for mut reader in [
            TextReader::new(
                "jAÉ\tAaaA Élan away, away. ".repeat(16),
                FONT,
                &actual,
                style,
            )
            .unwrap(),
            TextReader::from_epub_with_fonts(
                epub_with_body(&body),
                FontFamily::regular(FONT).with_synthetic_styles(),
                &actual,
                style,
            )
            .unwrap(),
            TextReader::from_epub_with_fonts(
                epub_with_body(&body),
                FontFamily::regular(FONT).with_italic(FONT).with_bold(FONT),
                &actual,
                style,
            )
            .unwrap()
            .with_layout(LayoutOptions {
                bold: true,
                hyphenate: true,
                ..Default::default()
            })
            .unwrap(),
        ] {
            for justified in [true, false] {
                reader.set_justified(justified);
                let anchor = reader.position();
                let ranges = [0..4, 10..16];
                reader.render_highlights(&mut actual, &ranges);
                reader.paint_page(&mut reference, &ranges, mono::Ink::default());
                assert!(
                    actual.pixels() == reference.pixels(),
                    "size {size} justified {justified}"
                );
                assert_eq!(anchor, reader.position());
            }
        }
    }
}
