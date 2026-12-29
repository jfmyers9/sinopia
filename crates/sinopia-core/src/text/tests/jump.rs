use super::*;
use crate::{CacheKey, EpubLimits, ReadAt, ReaderCache, controls::ReaderScreen};
use alloc::format;
use core::cell::Cell;

fn resolve(mut scan: Jump, book: &TextReader<'_>) -> Option<ReadingPosition> {
    let before = (book.position(), book.indexed_pages(), book.page_number());
    while !scan.advance(book).unwrap() {
        assert!(scan.position().is_none());
    }
    assert!(scan.advance(book).unwrap());
    assert_eq!(
        before,
        (book.position(), book.indexed_pages(), book.page_number())
    );
    scan.position()
}

fn check_pages(mut book: TextReader<'_>) {
    let mut number = 1;
    loop {
        assert_eq!(resolve(Jump::page(number), &book), Some(book.position()));
        if let Some(chapter) = book.chapter_index() {
            let local = book.progress().page;
            assert_eq!(
                resolve(Jump::chapter_page(chapter, local), &book),
                Some(book.position())
            );
            if book.progress().chapter_pages == Some(local) {
                assert_eq!(resolve(Jump::chapter_page(chapter, local + 1), &book), None);
            }
        }
        number += 1;
        if !book.try_turn(Input::Next).unwrap() {
            break;
        }
    }
    assert!(number > 3);
    assert_eq!(
        resolve(Jump::chapter_page(book.chapter_count(), 1), &book),
        None
    );
    assert_eq!(resolve(Jump::chapter_page(0, 0), &book), None);
    assert_eq!(resolve(Jump::page(number), &book), None);
    assert_eq!(resolve(Jump::page(0), &book), None);
    assert_eq!(resolve(Jump::page(1), &book).unwrap().byte_offset, 0);
}

#[test]
fn one_based_pages_follow_actual_turns_and_use_the_current_layout() {
    let panel = frame(220, 180);
    let plain = "Café, e\u{301}lan and tide.\n".repeat(22);
    let style = TextStyle::new(20);
    let book = TextReader::with_first_page_inset(&plain[..], FONT, &panel, style, 40).unwrap();
    check_pages(book);
    let bytes = &include_bytes!("../../../tests/fixtures/the-tide-clock.epub")[..];
    let opts = LayoutOptions {
        indent: 15,
        paragraph_gap: 6,
        hyphenate: true,
        ..Default::default()
    };
    let eager =
        TextReader::from_epub(Rc::new(Epub::load(bytes).unwrap()), FONT, &panel, style).unwrap();
    let streamed = TextReader::from_publication(
        Rc::new(Publication::open(bytes).unwrap()),
        0,
        FONT,
        &panel,
        style,
    )
    .unwrap();
    check_pages(eager.with_layout(opts).unwrap());
    check_pages(streamed.with_layout(opts).unwrap());
}

#[test]
fn whole_book_scalar_percentages_round_trip_across_reflow() {
    let bytes = &include_bytes!("../../../tests/fixtures/the-tide-clock.epub")[..];
    let panel = frame(220, 240);
    let style = TextStyle::new(20);
    let eager =
        TextReader::from_epub(Rc::new(Epub::load(bytes).unwrap()), FONT, &panel, style).unwrap();
    let publication = Rc::new(Publication::open(bytes).unwrap());
    let streamed =
        TextReader::from_publication(publication.clone(), 1, FONT, &panel, style).unwrap();
    for percent in [0, 1, 20, 50, 72, 99, 100, 101] {
        let at = resolve(Jump::percent(percent), &streamed);
        assert_eq!(at, resolve(Jump::percent(percent), &eager));
        #[cfg(feature = "sync")]
        assert_eq!(
            at,
            crate::location::approximate(&publication, f64::from(percent) / 100.0)
        );
    }
    let mut screen = ReaderScreen::new(streamed, FONT, 20);
    let original = resolve(Jump::percent(12), screen.reader()).unwrap();
    assert!(screen.restore(original).unwrap());
    let at = resolve(Jump::percent(72), screen.reader()).unwrap();
    assert_ne!(at.chapter, original.chapter);
    assert!(screen.restore(at).unwrap());
    assert!(screen.resize(&frame(310, 400), 140).unwrap());
    assert_eq!(screen.anchor(), at);
    assert_eq!(resolve(Jump::percent(72), screen.reader()), Some(at));
    assert!(screen.restore(original).unwrap());
    assert_eq!(screen.anchor(), original);
}

#[test]
fn percentage_respects_unicode_and_whitespace_across_steps() {
    let panel = frame(200, 240);
    let text = format!("{}🌊{}G  ", "x".repeat(4095), " ".repeat(5000));
    let book = reader(&text, &panel);
    for percent in [0, 20, 45, 50, 72, 100] {
        let at = resolve(Jump::percent(percent), &book).unwrap();
        let index = text.chars().count() * percent as usize / 100;
        let want = text
            .char_indices()
            .skip(index)
            .find(|(_, c)| !c.is_whitespace())
            .map_or(text.find('G').unwrap(), |(i, _)| i);
        assert_eq!(
            at,
            ReadingPosition {
                chapter: None,
                byte_offset: want as u64
            }
        );
    }
    let unicode = reader("åê🌊bçd", &panel);
    assert_eq!(resolve(Jump::percent(50), &unicode).unwrap().byte_offset, 8);
    let mut stopped = Jump::percent(20);
    assert!(!stopped.advance(&book).unwrap());
    assert!(stopped.advance(&reader(&text[..10], &panel)).is_err());
    assert_eq!(book.indexed_pages(), 1);
    assert!(book.id.get().is_none());
}

struct SourceProbe<'a>(&'a [u8], &'a Cell<usize>);
impl ReadAt for SourceProbe<'_> {
    type Error = &'static str;
    fn size(&self) -> Result<u64, Self::Error> {
        Ok(self.0.len() as u64)
    }
    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Self::Error> {
        self.1.set(self.1.get() + buf.len());
        self.0.read_exact_at(offset, buf).map_err(|_| "read")
    }
}
struct CacheProbe<'a>(&'a Cell<usize>);
impl ReaderCache for CacheProbe<'_> {
    fn load(&self, _: CacheKey) -> Option<Vec<u8>> {
        self.0.set(self.0.get() + 1);
        None
    }
    fn store(&self, _: CacheKey, _: &[u8]) {
        self.0.set(self.0.get() + 1);
    }
}

#[test]
fn one_decoder_block_per_step_even_through_hidden_markup_and_no_cache_changes() {
    let bytes = epub_bytes(&format!(
        "<script>{}</script><p>{}</p>",
        "x".repeat(128 << 10),
        "café 🌊 ".repeat(1200)
    ));
    let (read, cache) = (Cell::new(0), Cell::new(0));
    let limits = EpubLimits {
        collected_chapter_bytes: 1,
        ..EpubLimits::embedded()
    };
    let publication = Publication::with_limits(SourceProbe(&bytes, &read), limits)
        .unwrap()
        .with_cache(CacheProbe(&cache));
    assert!(matches!(publication.open_chapter(0), Err(EpubError::Limit)));
    let mut book = TextReader::from_publication(
        Rc::new(publication),
        0,
        FONT,
        &frame(240, 320),
        TextStyle::new(20),
    )
    .unwrap();
    let before = book.position();
    let mut expected = None;
    for mut scan in [Jump::percent(72), Jump::page(26)] {
        cache.set(0);
        let mut steps = 0;
        loop {
            read.set(0);
            let done = scan.advance(&book).unwrap();
            assert!(read.get() <= 4096);
            steps += 1;
            if done {
                break;
            }
        }
        assert!(steps > 32);
        assert_eq!(cache.get(), 0);
        assert_eq!(book.position(), before);
        assert!(scan.position().is_some());
        expected = scan.position();
    }
    for _ in 1..26 {
        assert!(book.try_turn(Input::Next).unwrap());
    }
    assert_eq!(expected, Some(book.position()));
}

#[test]
fn late_archive_failure_leaves_the_current_page_usable() {
    let mut bytes = epub_bytes(&format!("<p>{}tail</p>", "tide ".repeat(2000)));
    let tail = bytes.windows(4).position(|w| w == b"tail").unwrap();
    bytes[tail] = b's'; // CRC mismatch at the end of a later decoder block.
    let mut book = TextReader::from_publication(
        Rc::new(Publication::open(&bytes[..]).unwrap()),
        0,
        FONT,
        &frame(240, 320),
        TextStyle::new(20),
    )
    .unwrap();
    let before = (book.position(), book.indexed_pages());
    for mut scan in [Jump::percent(5), Jump::page(usize::MAX)] {
        while let Ok(done) = scan.advance(&book) {
            assert!(!done);
        }
        assert_eq!(scan.position(), None);
        assert_eq!(before, (book.position(), book.indexed_pages()));
    }
    while let Ok(more) = book.index_chapter_idle() {
        assert!(more);
    }
    assert!(!book.index_chapter_idle().unwrap());
    assert_eq!(book.progress().chapter_pages, None);
    assert_eq!(book.position(), before.0);
    assert!(book.try_turn(Input::Next).unwrap());
}

#[test]
fn chapter_ticks_preserve_navigation_bound_work_and_reset_on_reflow() {
    let bytes = epub_bytes(&format!(
        "<p>{}</p><script>{}</script><p>{}</p>",
        "Sea and sky. ".repeat(1000),
        "x".repeat(32000),
        "Tide chart. ".repeat(1200)
    ));
    let (read, cache) = (Cell::new(0), Cell::new(0));
    let publication = Publication::with_limits(SourceProbe(&bytes, &read), EpubLimits::embedded())
        .unwrap()
        .with_cache(CacheProbe(&cache));
    let mut r = TextReader::from_publication(
        Rc::new(publication),
        0,
        FONT,
        &frame(240, 320),
        TextStyle::new(20),
    )
    .unwrap();
    read.set(0);
    cache.set(0);
    let mut marks = Vec::new();
    r.chapter_boundaries(|i, x| marks.push((i, x)));
    assert_eq!(marks, [(0, 0), (1, 1000)]);
    assert!(r.estimated_chapter_percent().is_some());
    assert_eq!(read.get(), 0);
    let mut steps = 0;
    loop {
        let before = r.position();
        let indexed = r.indexed_pages();
        read.set(0);
        cache.set(0);
        let more = r.index_chapter_idle().unwrap();
        assert_eq!(r.position(), before);
        assert!(read.get() <= 4096 && r.indexed_pages() <= indexed + 1);
        assert_eq!(cache.get(), 0);
        steps += 1;
        assert!(steps < 2000);
        if !more {
            break;
        }
        if steps == 3 || steps == 20 {
            assert!(r.try_turn(Input::Next).unwrap());
        }
    }
    let total = r.progress().chapter_pages.unwrap();
    assert!(total > 64);
    assert_eq!(r.estimated_chapter_percent(), None);
    let mut reference = TextReader::from_publication(
        Rc::new(Publication::open(bytes.as_slice()).unwrap()),
        0,
        FONT,
        &frame(240, 320),
        TextStyle::new(20),
    )
    .unwrap();
    assert_eq!(reference.index_more(2000), Some(total));
    let anchor = r.position();
    assert!(r.try_restyle(FONT, TextStyle::new(26)).unwrap());
    assert_eq!(r.progress().chapter_pages, None);
    assert!(r.page_range().contains(&(anchor.byte_offset as usize)));
    while r.index_chapter_idle().unwrap() {}
    assert!(r.progress().chapter_pages.unwrap() > total);
}
