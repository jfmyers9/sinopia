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
