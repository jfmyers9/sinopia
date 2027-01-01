use super::*;
use crate::{CacheKey, ReadAt, ReaderCache};
use alloc::{collections::BTreeMap, format};
use core::cell::{Cell, RefCell};

fn options() -> LayoutOptions {
    LayoutOptions {
        left: Some(17),
        right: Some(31),
        top: Some(12),
        bottom: Some(24),
        indent: 26,
        paragraph_gap: 8,
        bold: true,
        hyphenate: true,
        ..Default::default()
    }
}

#[test]
fn four_edges_weight_and_multiple_underlines_agree_with_hits() {
    let text = "Élan from the café\nSun over water";
    for format in [PixelFormat::Mono1, PixelFormat::Gray8] {
        let mut panel = Frame::with_format(280, 160, format, 280 * 160).unwrap();
        let normal = reader(text, &panel)
            .with_layout(LayoutOptions {
                bold: false,
                ..options()
            })
            .unwrap();
        let bold = reader(text, &panel).with_layout(options()).unwrap();
        assert_eq!(bold.layout_options(), options());
        assert!(bold.publication().is_none());
        assert_eq!(bold.metrics.width, 232.);
        assert_eq!(bold.metrics.height, 124);
        assert_eq!(normal.page_range(), bold.page_range());
        let ink = |p: &Frame| {
            p.pixels()
                .iter()
                .map(|v| 255 - usize::from(*v))
                .sum::<usize>()
        };
        normal.render(&mut panel);
        let light = ink(&panel);
        bold.render(&mut panel);
        assert!(ink(&panel) > light);
        let original = panel.pixels().to_vec();
        assert_eq!(bold.page_byte_at(43, 11), None);
        assert_eq!(bold.page_byte_at(42, 13), None);
        assert_eq!(bold.page_byte_at(43, 13), Some(0));
        let second = bold.visible[1].top;
        let height = bold.metrics.font.height() as usize;
        assert_eq!(second, height + 1 + 5 + 8);
        assert_eq!(bold.page_byte_at(46, (12 + height + 2) as u16), None);
        let at = text.find("Sun").unwrap();
        assert_eq!(bold.page_byte_at(43, (second + 13) as u16), Some(at));
        bold.render_highlights(&mut panel, &[1..4, 200..usize::MAX]);
        assert_eq!(panel.pixels(), original);
        bold.render_highlights(&mut panel, &[at..at + 3, 0..5]);
        for y in [12 + height, 12 + height + second] {
            assert_eq!(panel.gray_at(44, y), 0);
            assert_eq!(panel.gray_at(41, y), 255);
            assert_eq!(panel.gray_at(110, y), 255);
        }
        bold.render(&mut panel);
        assert_eq!(panel.pixels(), original);
    }
}

#[test]
fn discretionary_breaks_only_paint_on_wrap_and_do_not_gain_source_bytes() {
    let mut narrow = frame(65, 26);
    let style = LayoutOptions {
        hyphenate: true,
        ..LayoutOptions::default()
    };
    reader("auto-", &narrow).render(&mut narrow);
    let expected = narrow.pixels().to_vec();
    for (text, first) in [("automatic", "auto"), ("auto\u{ad}matic", "auto\u{ad}")] {
        let mut r = reader(text, &narrow).with_layout(style).unwrap();
        assert_eq!(r.page_text(), first);
        assert!(r.visible[0].ending == Ending::Hyphen);
        r.render(&mut narrow);
        assert_eq!(narrow.pixels(), expected);
        assert_eq!(r.page_byte_at(36, 9), None);
        assert!(r.try_turn(Input::Next).unwrap());
        assert_eq!(r.page_range().start, first.len());
        assert_eq!(r.page_text(), "matic");
        assert!(r.try_turn(Input::Previous).unwrap());
        assert_eq!(r.page_text(), first);
    }
    let mut wide = frame(300, 100);
    let r = reader("auto\u{ad}matic", &wide).with_layout(style).unwrap();
    r.render(&mut wide);
    let unbroken = wide.pixels().to_vec();
    reader("automatic", &wide).render(&mut wide);
    assert_eq!(wide.pixels(), unbroken);
    assert_eq!(r.page_byte_at(39, 12), Some(6));
    for word in ["123456789012", "UPPERCASE", "éléphant", "x\u{301}yzxyzxyz"] {
        let r = reader(word, &narrow).with_layout(style).unwrap();
        assert!(r.visible[0].ending != Ending::Hyphen);
        assert!(word.is_char_boundary(r.page_range().end));
    }
}

#[test]
fn impossible_layout_rejected_and_failed_reflow_keeps_previous_page() {
    let panel = frame(240, 120);
    for bad in [
        LayoutOptions {
            left: Some(u16::MAX),
            ..options()
        },
        LayoutOptions {
            bottom: Some(u16::MAX),
            ..options()
        },
        LayoutOptions {
            indent: 192,
            ..options()
        },
        LayoutOptions {
            top: Some(93),
            ..options()
        },
    ] {
        assert!(matches!(
            reader("test", &panel).with_layout(bad),
            Err(EpubError::Layout(TextError::PageTooSmall))
        ));
    }
    let mut r = reader("between here and there", &panel)
        .with_layout(options())
        .unwrap();
    let page = r.page_range();
    assert!(
        r.try_reflow(FONT, &frame(60, 100), TextStyle::new(20), r.position())
            .is_err()
    );
    assert_eq!(r.page_range(), page);
    assert_eq!(r.layout_options(), options());
}

#[test]
fn reflow_and_chapter_changes_keep_insets_and_the_requested_passage() {
    let book = Rc::new(
        Publication::open(include_bytes!("../../../tests/fixtures/the-tide-clock.epub").as_slice())
            .unwrap(),
    );
    let mut panel = Frame::with_format(240, 200, PixelFormat::Mono1, 6000).unwrap();
    let mut r = TextReader::from_publication_with_inset(
        book.clone(),
        0,
        FONT,
        &panel,
        TextStyle::new(20),
        54,
    )
    .unwrap()
    .with_layout(options())
    .unwrap();
    assert!(core::ptr::eq(r.publication().unwrap(), book.as_ref()));
    r.set_justified(true);
    assert!(r.try_turn(Input::Next).unwrap());
    let anchor = r.position();
    for size in [21, 17, 20] {
        assert!(
            r.try_reflow(FONT, &panel, TextStyle::new(size), anchor)
                .unwrap()
        );
        assert!(r.page_range().contains(&(anchor.byte_offset as usize)));
        assert!(r.justified());
        assert_eq!(r.layout_options(), options());
        assert_eq!(r.metrics.height, 134);
        r.render(&mut panel);
        assert!(panel.pixels()[146 * 30..].iter().all(|b| *b == 255));
    }
    assert!(r.go_to_chapter(1).unwrap());
    assert_eq!(r.layout_options(), options());
    assert!(r.try_restore_position(anchor).unwrap());
    assert_eq!(r.position(), anchor);
    assert!(r.try_restyle(FONT, TextStyle::new(19)).unwrap());
    assert_eq!(r.metrics.width, 192.);
    assert_eq!(r.metrics.height, 134);
}

#[derive(Default, Clone)]
struct Cache(Rc<RefCell<BTreeMap<CacheKey, Vec<u8>>>>);
impl ReaderCache for Cache {
    fn load(&self, key: CacheKey) -> Option<Vec<u8>> {
        self.0.borrow().get(&key).cloned()
    }
    fn store(&self, key: CacheKey, record: &[u8]) {
        self.0.borrow_mut().insert(key, record.into());
    }
}

#[test]
fn cold_and_warm_stream_match_eager_at_block_and_paragraph_boundaries() {
    // The two LFs fall in one cache block and the new paragraph in the next.
    let body = format!(
        "<p>{}blue</p><p>{}</p>",
        "automatic ".repeat(409),
        "photograph ".repeat(900)
    );
    let file = epub_bytes(&body);
    let panel = frame(226, 140);
    let cache = Cache::default();
    let open = |opts| {
        let book = Publication::open(file.as_slice())
            .unwrap()
            .with_cache(cache.clone());
        TextReader::from_publication(Rc::new(book), 0, FONT, &panel, TextStyle::new(20))
            .unwrap()
            .with_layout(opts)
            .unwrap()
    };
    let opts = LayoutOptions {
        paragraph_gap: u16::MAX,
        ..options()
    };
    let mut eager = TextReader::from_epub(epub_with_body(&body), FONT, &panel, TextStyle::new(20))
        .unwrap()
        .with_layout(opts)
        .unwrap();
    let mut cold = open(opts);
    let mut target = None;
    loop {
        let start = cold.page_range().start;
        assert_eq!(cold.page_range(), eager.page_range());
        assert_eq!(cold.page_text(), eager.page_text());
        let indent = if start == 0 || start == 4096 { 26 } else { 0 };
        assert_eq!(cold.visible_lines().1[0].indent, indent);
        if start == 4096 {
            target = Some(cold.position());
        }
        if !cold.try_turn(Input::Next).unwrap() {
            break;
        }
        assert!(eager.try_turn(Input::Next).unwrap());
    }
    let mut warm = open(opts);
    assert_eq!(warm.indexed_pages(), cold.indexed_pages());
    assert!(warm.try_restore_position(target.unwrap()).unwrap());
    assert_eq!(warm.page_range().start, 4096);
    assert_eq!(warm.page_byte_at(44, 16), Some(0));
    assert!(warm.try_turn(Input::Previous).unwrap());
    assert_eq!(warm.page_range().end, 4096);
    let other_gap = open(options());
    assert_eq!(other_gap.indexed_pages(), 1);
}

#[test]
fn configure_and_repaint_keep_the_first_stream_window_bounded() {
    struct Count<'a>(&'a [u8], &'a Cell<usize>);
    impl ReadAt for Count<'_> {
        type Error = &'static str;
        fn size(&self) -> Result<u64, Self::Error> {
            Ok(self.0.len() as u64)
        }
        fn read_exact_at(&self, at: u64, out: &mut [u8]) -> Result<(), Self::Error> {
            self.1.set(self.1.get() + out.len());
            self.0.read_exact_at(at, out).map_err(|_| "fixture")
        }
    }
    let bytes = epub_bytes(&"automatic".repeat(30_000));
    let count = Cell::new(0);
    let book = Publication::open(Count(&bytes, &count)).unwrap();
    let mut panel = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
    let r =
        TextReader::from_publication(Rc::new(book), 0, FONT, &panel, TextStyle::new(24)).unwrap();
    let before = count.get();
    assert!(before < bytes.len() / 4);
    let r = r.with_layout(options()).unwrap();
    assert_eq!(r.indexed_pages(), 1);
    assert!(r.page_text().len() < 2048);
    let Source::Stream(_, pages) = &r.source else {
        unreachable!()
    };
    let snapshot = &pages.visible;
    // Retained heap for normalized page text, break positions and spans.
    // Excludes the decoder, sliding input window, font, stack and frame.
    let retained = snapshot.text.capacity()
        + snapshot.lines.capacity() * size_of::<Line>()
        + snapshot.spans.capacity() * size_of::<StyleSpan>();
    assert!(retained <= 2048, "{retained} bytes");
    r.render_highlights(&mut panel, &[0..12, 14..33]);
    assert_eq!(count.get(), before);
}

#[test]
fn paragraph_spacing_keeps_hard_breaks_and_does_not_indent_a_continuation() {
    let file = epub_bytes("<p>Sun<br/>Moon</p><p>Clouds</p>");
    let panel = frame(280, 240);
    for paragraph_gap in [0, 1, 8] {
        let reader = TextReader::from_publication(
            Rc::new(Publication::open(file.as_slice()).unwrap()),
            0,
            FONT,
            &panel,
            TextStyle::new(20),
        )
        .unwrap()
        .with_layout(LayoutOptions {
            paragraph_gap,
            right: None,
            ..options()
        })
        .unwrap();
        assert_eq!(reader.metrics.width, 238.);
        assert_eq!(reader.page_text(), "Sun\nMoon\n\nClouds\n");
        let [sun, moon, clouds] = reader.visible_lines().1 else {
            panic!("expected three lines")
        };
        assert_eq!((sun.indent, moon.indent, clouds.indent), (26, 0, 26));
        assert_eq!(
            clouds.top - moon.top,
            moon.top - sun.top + usize::from(paragraph_gap)
        );
    }
}

#[test]
fn automatic_first_lines_keep_their_indent_with_justification_and_reflow() {
    let body = "<p>First.</p><p>April brought rain and a cold wind to the coast.\
                <br/>Blue sky.</p><p>Evening.</p>";
    let file = epub_bytes(body);
    let opts = LayoutOptions {
        indent_mode: crate::IndentMode::Auto,
        ..Default::default()
    };
    for format in [PixelFormat::Mono1, PixelFormat::Gray8] {
        let mut panel = Frame::with_format(286, 380, format, 286 * 380).unwrap();
        let style = TextStyle::new(20);
        let mut book = TextReader::from_publication(
            Publication::open(&file[..]).unwrap().into(),
            0,
            FONT,
            &panel,
            style,
        )
        .unwrap()
        .with_layout(opts)
        .unwrap();
        let anchor = book.position();
        for size in [20, 24] {
            if size != style.font_size {
                assert!(book.try_restyle(FONT, TextStyle::new(size)).unwrap());
            }
            for justified in [true, false, true] {
                book.set_justified(justified);
                let mut at = 0;
                let lines = book.visible_lines().1;
                assert!(lines.len() >= 5);
                for line in lines {
                    let content = &book.page_text()[at..line.end];
                    let indent = if content.starts_with("April") || content.starts_with("Evening") {
                        size
                    } else {
                        0
                    };
                    assert_eq!(line.indent, indent, "{content:?}");
                    let y = book.metrics.top() as u16 + line.top as u16 + 5;
                    let left = book.metrics.left() as u16 + indent;
                    assert_eq!(book.page_byte_at(left - 1, y), None);
                    assert_eq!(book.page_byte_at(left, y), Some(at));
                    at = line.end;
                }
                assert_eq!(at, book.page_text().len());
                assert_eq!(book.position(), anchor);
                book.render(&mut panel);
            }
        }
    }
}

#[test]
fn indent_survives_cache_boundaries_and_does_not_leak_to_continuations() {
    let body = format!(
        "<p>{0}blue</p><p>{0}blue</p><p style='text-indent:1.5em'>{1}</p>",
        "automatic ".repeat(409),
        "photograph ".repeat(160)
    );
    let file = epub_bytes(&body);
    let panel = frame(220, 158);
    let cache = Cache::default();
    let open = |mode, ignore| {
        let book = Publication::open(file.as_slice())
            .unwrap()
            .with_cache(cache.clone());
        TextReader::from_publication(Rc::new(book), 0, FONT, &panel, TextStyle::new(20))
            .unwrap()
            .with_layout(LayoutOptions {
                paragraph_gap: u16::MAX,
                indent_mode: mode,
                ignore_publisher_spacing: ignore,
                ..Default::default()
            })
            .unwrap()
    };
    use crate::IndentMode::{Auto, Fixed, Publisher};
    for (mode, ignore, indents) in [
        (Auto, false, [20, 30]),
        (Auto, true, [20, 20]),
        (Publisher, false, [0, 30]),
        (Fixed, false, [0, 0]),
    ] {
        let mut cold = open(mode, ignore);
        // The first page is the same in these layouts, later pages differ.
        assert_eq!(cold.indexed_pages(), 1);
        let mut targets = Vec::new();
        loop {
            let start = cold.page_range().start;
            let indent = match start {
                4096 => indents[0],
                8192 => indents[1],
                _ => 0,
            };
            let first = &cold.visible_lines().1[0];
            assert_eq!(first.indent, indent);
            if start == 4096 || start == 8192 {
                targets.push((cold.position(), indent));
            }
            if !cold.try_turn(Input::Next).unwrap() {
                break;
            }
        }
        assert_eq!(targets.len(), 2);
        for (target, indent) in targets.into_iter().rev() {
            let mut warm = open(mode, ignore);
            assert_eq!(warm.indexed_pages(), cold.indexed_pages());
            assert!(warm.try_restore_position(target).unwrap());
            assert_eq!(warm.position(), target);
            assert_eq!(
                warm.visible_lines().1[0].indent,
                indent,
                "{mode:?} {target:?}"
            );
        }
    }
}
