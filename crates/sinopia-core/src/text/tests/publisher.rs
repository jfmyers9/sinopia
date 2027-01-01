use super::*;

#[test]
fn scripts_share_advances_with_hit_testing_and_highlights_in_aligned_blocks() {
    let body = "<p style='text-align:right'>2<sup>2</sup><sub>2</sub>2</p>\
        <p align='center'><span style='vertical-align:super'>22</span></p>";
    let file = epub_bytes(body);
    let style = TextStyle::new(40);
    for format in [PixelFormat::Gray8, PixelFormat::Mono1] {
        let mut panel = Frame::with_format(360, 280, format, 360 * 280).unwrap();
        let mut expected = None;
        for mut reader in [
            TextReader::from_epub(epub_with_body(body), FONT, &panel, style).unwrap(),
            TextReader::from_publication(
                Rc::new(Publication::open(file.as_slice()).unwrap()),
                0,
                FONT,
                &panel,
                style,
            )
            .unwrap(),
        ] {
            reader.set_justified(true);
            assert_eq!(reader.page_text(), "2222\n\n22\n");
            reader.render(&mut panel);
            let y = style.margin + 12;
            let column = |offset| {
                (0..360)
                    .find(|&x| reader.page_byte_at(x, y) == Some(offset))
                    .unwrap()
            };
            let columns = [
                column(0),
                column(1),
                column(2),
                column(3),
                360 - style.margin,
            ];
            assert!(columns[0] > 230);
            let widths = columns
                .windows(2)
                .map(|pair| pair[1] - pair[0])
                .collect::<Vec<_>>();
            assert!(widths[1] < widths[0] && widths[2] < widths[3]);
            assert!(widths[1].abs_diff(widths[2]) <= 1);
            assert_eq!(reader.page_byte_at(120, y), None);
            let top = usize::from(style.margin);
            let bottom = top + reader.metrics.font.height() as usize;
            let ink = |i: usize| {
                (top..bottom)
                    .find(|&row| {
                        (columns[i]..columns[i + 1])
                            .any(|x| panel.gray_at(usize::from(x), row) < 255)
                    })
                    .unwrap()
            };
            assert!(ink(1) < ink(0) && ink(0) < ink(2));
            let center_y = reader.visible_lines().1.last().unwrap().top as u16 + y;
            assert!(reader.page_byte_at(180, center_y).is_some());
            assert_eq!(reader.page_byte_at(220, center_y), None);
            reader.render_selection(&mut panel, Some(1..3));
            assert_eq!(panel.gray_at(usize::from(columns[1] + 1), bottom), 0);
            assert_eq!(panel.gray_at(usize::from(columns[3] + 1), bottom), 255);
            if let Some(pixels) = expected {
                assert_eq!(panel.pixels(), pixels);
            }
            expected = Some(panel.pixels().to_vec());
        }
    }
}

#[test]
fn inherited_style_and_script_wrapping_survive_reflow_with_single_font() {
    let file = epub_bytes(
        "<p style='font-style:italic;font-weight:700'>\
         <sup>2222222222</sup><br/>2222222222</p>",
    );
    let mut panel = frame(210, 360);
    let style = TextStyle {
        font_size: 40,
        margin: 20,
        line_gap: 4,
    };
    let mut reader = TextReader::from_publication_with_inset(
        Rc::new(Publication::open(file.as_slice()).unwrap()),
        0,
        FONT,
        &panel,
        style,
        16,
    )
    .unwrap();
    // Reduced figures fit in 170 pixels, full-sized ones wrap.
    let lines = reader.visible_lines().1;
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].end, 11);
    assert_eq!(reader.page_text(), "2222222222\n2222222222\n");
    assert!(reader.metrics.styled.is_none()); // No heap of alternate faces.
    reader.render(&mut panel);
    let original = crc32fast::hash(panel.pixels());
    let anchor = reader.position();
    assert!(reader.try_restyle(FONT, TextStyle::new(28)).unwrap());
    assert!(
        reader
            .try_relayout(FONT, None, style, LayoutOptions::default(), anchor)
            .unwrap()
    );
    reader.render(&mut panel);
    assert_eq!(crc32fast::hash(panel.pixels()), original);
    assert_eq!(reader.position(), anchor);
}

#[test]
fn indent_overrides_preserve_author_spacing_and_scene_breaks_at_zero_gap() {
    use crate::IndentMode::{Auto, Fixed, Publisher};

    let body = "<h1>One</h1><p>Start</p><p>Next</p>\
        <p style='text-indent:1.5em'>Deep</p><p style='text-indent:0'>Flush</p>\
        <p style='margin-top:2em'>Later</p><p></p><p>After</p>";
    let panel = frame(280, 520);
    let style = TextStyle::new(20);
    let file = epub_bytes(body);
    for (mode, ignore, px, indents) in [
        (Auto, false, 0, [0, 20, 30, 0, 0, 0]),
        (Auto, true, 0, [0, 20, 20, 20, 20, 0]),
        (Publisher, false, 0, [0, 0, 30, 0, 0, 0]),
        (Fixed, false, 0, [0; 6]),
        (Auto, false, 14, [14; 6]),
    ] {
        let mut book = TextReader::from_publication(
            Publication::open(&file[..]).unwrap().into(),
            0,
            FONT,
            &panel,
            style,
        )
        .unwrap()
        .with_layout(LayoutOptions {
            indent_mode: mode,
            ignore_publisher_spacing: ignore,
            indent: px,
            ..Default::default()
        })
        .unwrap();
        book.set_justified(true);
        let [title, start, next, deep, flush, later, after] = book.visible_lines().1 else {
            panic!("expected one heading and six body lines");
        };
        assert_eq!(title.indent, 0);
        assert_eq!(
            [start, next, deep, flush, later, after].map(|l| l.indent),
            indents
        );
        let step = next.top - start.top;
        assert_eq!(deep.top - next.top, step);
        assert_eq!(flush.top - deep.top, step);
        assert_eq!(later.top - flush.top, step + if ignore { 0 } else { 40 });
        assert_eq!(after.top - later.top, step + 20);
        assert_eq!(
            book.page_byte_at(60, style.margin + after.top as u16 - 5),
            None
        );
        assert_eq!(
            book.page_text(),
            "One\n\nStart\n\nNext\n\nDeep\n\nFlush\n\nLater\n\nAfter\n"
        );
    }
}

#[test]
fn large_gap_at_a_page_boundary_preserves_prerender_jump_and_restore() {
    let body = "<p>A</p><p style='margin-top:7em;text-indent:7em'>B</p><p></p><p>C</p>";
    let file = epub_bytes(body);
    for height in [75, 98] {
        let panel = || Frame::with_format(112, height, PixelFormat::Mono1, 14 * 98).unwrap();
        let style = TextStyle::new(20);
        let options = LayoutOptions {
            indent_mode: crate::IndentMode::Auto,
            ..Default::default()
        };
        let mut expected = panel();
        let mut eager = TextReader::from_epub(epub_with_body(body), FONT, &expected, style)
            .unwrap()
            .with_layout(options)
            .unwrap();
        let mut book = TextReader::from_publication(
            Publication::open(&file[..]).unwrap().into(),
            0,
            FONT,
            &expected,
            style,
        )
        .unwrap()
        .with_layout(options)
        .unwrap();
        while book.index_chapter_idle().unwrap() {}
        assert_eq!(book.progress().chapter_pages, Some(3));
        for page in 2..=3 {
            let mut jump = Jump::chapter_page(0, page);
            while !jump.advance(&book).unwrap() {}
            let anchor = jump.position().unwrap();
            while book.prerender_next(&[], || Some(panel())) {}
            assert!(book.next_ready());
            assert!(book.try_turn(Input::Next).unwrap());
            assert!(eager.try_turn(Input::Next).unwrap());
            assert_eq!(book.position(), anchor);
            assert_eq!(book.page_range(), eager.page_range());
            let line = &book.visible_lines().1[0];
            assert!(line.top <= 20);
            if height == 98 {
                assert_eq!(line.top, 20);
            }
            assert!(line.indent <= 62 / 3);
            eager.render(&mut expected);
            let mut actual = panel();
            assert!(book.use_prerender(&mut actual));
            assert_eq!(actual.pixels(), expected.pixels());
            assert!(book.try_turn(Input::Previous).unwrap());
            assert!(book.try_restore_position(anchor).unwrap());
            book.render(&mut actual);
            assert_eq!(actual.pixels(), expected.pixels());
        }
    }
}
