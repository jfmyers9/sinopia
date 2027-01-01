use super::*;

// Deliberately reverse the advance of each UTF-16 unit to test visual input
// without depending on a platform-specific font or rasterizer.
fn reverse(
    text: &str,
    (width, height): (usize, usize),
    style: (bool, bool),
    ink: &mut [u8],
    carets: &mut [f32],
) -> bool {
    assert_eq!(text, "海岸");
    assert_eq!(style, (true, false));
    assert!(ink.is_empty() || ink.len() == width * height);
    ink.fill(255);
    carets.copy_from_slice(&[width as f32, width as f32 / 2., 0.]);
    true
}

#[test]
fn streamed_styled_run_keeps_anchors_and_uses_visual_carets_after_reflow() {
    let mut panel = frame(480, 800);
    let bytes = epub_bytes("<p>West <strong>海岸</strong> East</p>");
    let mut book = TextReader::from_publication(
        Publication::open(&bytes[..]).unwrap().into(),
        0,
        FONT,
        &panel,
        TextStyle::new(24),
    )
    .unwrap();
    let start = book.position();
    let page = book.page_range();
    book.render(&mut panel);
    let before = panel.pixels().to_vec();
    book.set_shaper(reverse);
    book.render(&mut panel);
    assert!(before != panel.pixels());
    assert_eq!(book.position(), start);
    assert_eq!(book.page_range(), page);
    assert!(
        book.try_reflow(FONT, &panel, TextStyle::new(30), start)
            .unwrap()
    );
    let offset = book.page_text().find("海岸").unwrap();
    let mut earlier = 0;
    for x in 0..480 {
        if let Some(at) = book.page_byte_at(x, 50) {
            if at == offset + 3 {
                earlier = x;
            }
            if at == offset {
                assert!(earlier > 0 && earlier < x);
                return;
            }
        }
    }
    panic!("missing reverse hit");
}

#[test]
fn a_declined_run_keeps_the_portable_glyphs_and_page_bounds() {
    let mut panel = frame(480, 800);
    let mut book = reader("A海岸 and café.", &panel);
    book.render(&mut panel);
    let before = panel.pixels().to_vec();
    let position = book.position();
    book.set_shaper(|text, _, _, _, _| {
        assert_eq!(text, "海岸");
        false
    });
    book.render(&mut panel);
    assert!(before == panel.pixels());
    assert_eq!(position, book.position());
}

#[test]
fn hostile_line_caps_even_declined_calls_and_ink_storage() {
    use core::sync::atomic::{AtomicUsize, Ordering};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    static INK: AtomicUsize = AtomicUsize::new(0);
    let mut panel = frame(6000, 30);
    let text = "海A".repeat(128);
    let mut book = reader(&text, &panel);
    book.set_shaper(|text, _, _, ink, _| {
        assert_eq!(text, "海");
        CALLS.fetch_add(1, Ordering::Relaxed);
        INK.fetch_add(ink.len(), Ordering::Relaxed);
        false
    });
    book.render(&mut panel);
    assert_eq!(CALLS.load(Ordering::Relaxed), 64);
    assert!(INK.load(Ordering::Relaxed) <= 1024 * 1024);
}

#[test]
fn a_block_margin_on_the_first_glyph_keeps_its_shaped_run_intact() {
    let mut panel = frame(480, 800);
    let book = epub_with_body("<p style='margin-top:1em'><strong>海岸</strong></p>");
    let mut reader = TextReader::from_epub(book, FONT, &panel, TextStyle::new(24)).unwrap();
    reader.set_shaper(reverse);
    reader.render(&mut panel);
}
