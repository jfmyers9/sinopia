use super::*;
use crate::{CacheKey, EpubLimits, ReadAt, ReaderCache};
use alloc::format;
use core::cell::Cell;

fn find(reader: &TextReader<'_>, query: &str) -> Vec<SearchHit> {
    let mut search = Search::new(query).unwrap();
    while !search.advance(reader).unwrap() {}
    assert!(search.advance(reader).unwrap());
    search.results().to_vec()
}

#[test]
fn whitespace_case_expansions_and_overlaps_keep_source_boundaries() {
    let text = "☀ Straße\t \nΣίγμα Straße\u{2002}σίγμα. Banana";
    let book = reader(text, &frame(240, 320));
    let hits = find(&book, "  STRASSE    ΣΊΓΜΑ ");
    assert_eq!(hits.len(), 2);
    for hit in hits {
        assert_eq!(hit.start.chapter, None);
        let raw = &text[hit.start.byte_offset as usize..hit.end as usize];
        assert!(matches!(raw, "Straße\t \nΣίγμα" | "Straße\u{2002}σίγμα"));
        assert!(hit.excerpt.contains("Straße "));
        assert!(!hit.excerpt.contains(['\n', '\t']));
    }
    // A search for one S cannot select only half of ß.
    assert_eq!(find(&book, "s").len(), 2);
    let hits = find(&book, "ANA");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].start.byte_offset + 2, hits[1].start.byte_offset);
    assert!(matches!(Search::new(" \t\n"), Err(SearchError::Empty)));
    assert!(matches!(
        Search::new(&"x".repeat(257)),
        Err(SearchError::Limit)
    ));
    assert!(matches!(
        Search::with_limit("x", 0),
        Err(SearchError::Limit)
    ));
}

#[test]
fn long_txt_matches_across_utf8_and_whitespace_splits_with_no_indexing() {
    let text = format!("{}🌊Blue{}GREEN", "x".repeat(4095), "\r\n".repeat(40_000));
    let book = reader(&text, &frame(240, 320));
    let before = (book.position(), book.indexed_pages());
    let mut scan = Search::new("🌊blue green").unwrap();
    assert!(!scan.advance(&book).unwrap());
    assert!(scan.results().is_empty());
    assert!(matches!(
        scan.advance(&reader("different book", &frame(240, 320))),
        Err(SearchError::Changed)
    ));
    while !scan.advance(&book).unwrap() {}
    assert_eq!(scan.results().len(), 1);
    assert_eq!(scan.results()[0].start.byte_offset, 4095);
    assert_eq!(scan.results()[0].end, text.len() as u64);
    assert_eq!(before, (book.position(), book.indexed_pages()));
    assert!(
        book.id.get().is_none(),
        "search must not hash the full text"
    );
}

#[test]
fn caller_limit_stops_only_on_an_additional_match() {
    for (text, truncated) in [("aaaa", false), ("aaaaa", true)] {
        let book = reader(text, &frame(240, 320));
        let mut scan = Search::with_limit("aa", 3).unwrap();
        assert!(scan.advance(&book).unwrap());
        assert_eq!(scan.results().len(), 3);
        assert_eq!(scan.truncated(), truncated);
    }
    let text = "a".repeat(100_000);
    let book = reader(&text, &frame(240, 320));
    let mut scan = Search::new("a").unwrap();
    assert!(scan.advance(&book).unwrap());
    assert_eq!(scan.results().len(), Search::MAX_RESULTS);
    assert!(scan.truncated());
}

#[test]
fn eager_and_streamed_books_find_the_same_other_chapter_and_restore() {
    let bytes = &include_bytes!("../../../tests/fixtures/the-tide-clock.epub")[..];
    let panel = frame(320, 480);
    let eager = TextReader::from_epub(
        Rc::new(Epub::load(bytes).unwrap()),
        FONT,
        &panel,
        TextStyle::new(24),
    )
    .unwrap();
    let mut streamed = TextReader::from_publication(
        Rc::new(Publication::open(bytes).unwrap()),
        0,
        FONT,
        &panel,
        TextStyle::new(24),
    )
    .unwrap();
    let before = (streamed.position(), streamed.indexed_pages());
    let hits = find(&streamed, "green buoy");
    assert_eq!(hits, find(&eager, "GREEN BUOY"));
    assert_eq!(before, (streamed.position(), streamed.indexed_pages()));
    let hit = &hits[0];
    assert_eq!(hit.start.chapter, Some(1));
    assert!(streamed.try_restore_position(hit.start).unwrap());
    assert!(streamed.page_text().contains("Green Buoy"));
    let gap = eager.source.text();
    let boundary = Epub::load(bytes).unwrap().chapters()[1].start;
    let left = gap[..boundary].split_whitespace().next_back().unwrap();
    assert!(find(&streamed, &format!("{left} The Green Buoy")).is_empty());
}

struct Counted<'a> {
    bytes: &'a [u8],
    read: &'a Cell<usize>,
    fail: &'a Cell<bool>,
}

impl ReadAt for Counted<'_> {
    type Error = &'static str;
    fn size(&self) -> Result<u64, Self::Error> {
        Ok(self.bytes.len() as u64)
    }
    fn read_exact_at(&self, pos: u64, buf: &mut [u8]) -> Result<(), Self::Error> {
        if self.fail.get() {
            return Err("unavailable");
        }
        self.read.set(self.read.get() + buf.len());
        self.bytes.read_exact_at(pos, buf).map_err(|_| "read")
    }
}

struct Cache<'a>(&'a Cell<usize>);
impl ReaderCache for Cache<'_> {
    fn load(&self, _: CacheKey) -> Option<Vec<u8>> {
        self.0.set(self.0.get() + 1);
        None
    }
    fn store(&self, _: CacheKey, _: &[u8]) {
        self.0.set(self.0.get() + 1);
    }
}

#[test]
fn hidden_xhtml_yields_each_block_and_never_collects_the_section_or_writes_cache() {
    let body = format!(
        "<script>{}</script><p>{}Colour <em>blue</em> &amp; gold.</p>",
        "x".repeat(128 << 10),
        "z".repeat(4096 - 40)
    );
    let bytes = epub_bytes(&body);
    let (read, cache, fail) = (Cell::new(0), Cell::new(0), Cell::new(false));
    let limits = EpubLimits {
        collected_chapter_bytes: 1,
        ..EpubLimits::embedded()
    };
    let publication = Publication::with_limits(
        Counted {
            bytes: &bytes,
            read: &read,
            fail: &fail,
        },
        limits,
    )
    .unwrap()
    .with_cache(Cache(&cache));
    assert!(matches!(publication.open_chapter(0), Err(EpubError::Limit)));
    let book = TextReader::from_publication(
        Rc::new(publication),
        0,
        FONT,
        &frame(240, 320),
        TextStyle::new(20),
    )
    .unwrap();
    let before = (book.position(), book.indexed_pages());
    cache.set(0);
    let mut scan = Search::with_limit("COLOUR blue & gold", 1).unwrap();
    for _ in 0..32 {
        read.set(0);
        assert!(!scan.advance(&book).unwrap());
        assert_eq!(read.get(), 4096);
        assert!(scan.results().is_empty());
    }
    loop {
        read.set(0);
        let done = scan.advance(&book).unwrap();
        assert!(read.get() <= 4096);
        if done {
            break;
        }
    }
    assert_eq!(scan.results().len(), 1);
    let hit = &scan.results()[0];
    assert_eq!(hit.start.byte_offset, 4096 - 40);
    assert_eq!(
        hit.end,
        hit.start.byte_offset + "Colour blue & gold".len() as u64
    );
    assert!(hit.excerpt.contains("Colour blue & gold"));
    fail.set(true);
    let mut failed = Search::new("blue").unwrap();
    assert!(matches!(
        failed.advance(&book),
        Err(SearchError::Epub(EpubError::Storage(_)))
    ));
    assert_eq!(before, (book.position(), book.indexed_pages()));
    assert_eq!(cache.get(), 0);
}

#[test]
fn paged_search_resumes_inside_a_block_and_replays_the_same_overlapping_hits() {
    // 257 matches ends exactly on the first overflow. Last batches of one
    // and full batches must both terminate without an empty page.
    let panel = frame(240, 320);
    for count in [256, 257, 512, 513, 8120] {
        let text = "a".repeat(count + 1);
        let plain = reader(&text, &panel);
        let mut scan = Search::paged("aa", 0).unwrap();
        let mut seen = 0;
        loop {
            while !scan.advance(&plain).unwrap() {}
            for hit in scan.results() {
                assert_eq!(hit.start.byte_offset, seen as u64);
                assert_eq!(hit.end, seen as u64 + 2);
                seen += 1;
            }
            assert_eq!(scan.truncated(), seen < count);
            if !scan.next_batch() {
                break;
            }
        }
        assert_eq!(seen, count);
    }
}

#[test]
fn three_hundredth_casefolded_match_agrees_in_streamed_and_eager_epub_without_redecoding() {
    let panel = frame(320, 480);
    let text = "Straße blue ".repeat(800);
    let bytes = epub_bytes(&text);
    let (read, fail) = (Cell::new(0), Cell::new(false));
    let eager = TextReader::from_epub(
        Rc::new(Epub::load(bytes.as_slice()).unwrap()),
        FONT,
        &panel,
        TextStyle::new(24),
    )
    .unwrap();
    let streamed = TextReader::from_publication(
        Rc::new(
            Publication::open(Counted {
                bytes: &bytes,
                read: &read,
                fail: &fail,
            })
            .unwrap(),
        ),
        0,
        FONT,
        &panel,
        TextStyle::new(24),
    )
    .unwrap();
    for book in [&eager, &streamed] {
        let before = (book.position(), book.indexed_pages());
        let mut scan = Search::paged("STRASSE", 0).unwrap();
        let mut seen = 0;
        loop {
            loop {
                read.set(0);
                let done = scan.advance(book).unwrap();
                assert!(read.get() <= 4096);
                if done {
                    break;
                }
            }
            assert!(scan.results().len() <= Search::MAX_RESULTS);
            for hit in scan.results() {
                assert_eq!(hit.start.chapter, Some(0));
                assert_eq!(hit.start.byte_offset, seen * "Straße blue ".len() as u64);
                seen += 1;
            }
            if seen == 512 {
                let mut replay = Search::paged("STRASSE", 256).unwrap();
                while !replay.advance(book).unwrap() {}
                assert_eq!(scan.results(), replay.results());
                assert_eq!(
                    scan.results()[43].start.byte_offset,
                    299 * "Straße blue ".len() as u64
                );
            }
            if !scan.next_batch() {
                break;
            }
        }
        assert_eq!(seen, 800);
        assert_eq!(before, (book.position(), book.indexed_pages()));
    }
}

#[cfg(feature = "unicode-find")]
#[test]
fn canonical_spellings_keep_distinct_source_spans_case_and_accents() {
    let text = "é CAFÉ cafe\u{301} cafe café\u{323} í Ί 각";
    let panel = frame(240, 320);
    let book = reader(text, &panel);
    let spans = |query: &str| {
        find(&book, query)
            .into_iter()
            .map(|hit| &text[hit.start.byte_offset as usize..hit.end as usize])
            .collect::<Vec<_>>()
    };
    for query in ["café", "CAFE\u{301}"] {
        assert_eq!(spans(query), ["CAFÉ", "cafe\u{301}"]);
    }
    assert_eq!(spans("cafe"), ["cafe"]);
    assert!(spans("\u{301}").is_empty());
    assert_eq!(spans("CAFẸ\u{301}"), ["café\u{323}"]);
    assert_eq!(spans("ι\u{301}"), ["Ί"]);
    assert_eq!(spans("\u{1100}\u{1161}\u{11a8}"), ["각"]);
    assert!(find(&book, "café")[1].excerpt.contains("cafe\u{301}"));
}

#[cfg(feature = "unicode-find")]
#[test]
fn pending_accents_at_a_block_boundary_are_not_committed_early() {
    let text = format!("{}cafe\u{301} café cafe\u{301}", "x".repeat(4096 - 4));
    let panel = frame(240, 320);
    let book = reader(&text, &panel);
    let mut scan = Search::new("cafe").unwrap();
    assert!(!scan.advance(&book).unwrap());
    assert!(scan.results().is_empty());
    assert!(scan.advance(&book).unwrap());
    assert!(scan.results().is_empty());
    let hits = find(&book, "café");
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[0].start.byte_offset, 4092);
    assert_eq!(hits[0].end, 4098);
    assert_eq!(hits[2].end, text.len() as u64);
}

#[cfg(feature = "unicode-find")]
#[test]
fn streamed_overflow_hit_at_a_decoder_boundary_does_not_skip_the_next_block() {
    let panel = frame(240, 320);
    // Place the end of match 257 at the end of a 4 KiB decoder block,
    // then inside the block before its combining mark.
    let word = "cafe\u{301}";
    for split in [0, 2] {
        let padding = 4096 - "<html><body>".len() - 257 * word.len() + split;
        let text = format!("{}{}CAFÉ", "x".repeat(padding), word.repeat(257));
        let bytes = epub_bytes(&text);
        let style = TextStyle::new(24);
        let eager = TextReader::from_epub(
            Rc::new(Epub::load(bytes.as_slice()).unwrap()),
            FONT,
            &panel,
            style,
        )
        .unwrap();
        let streamed = TextReader::from_publication(
            Rc::new(Publication::open(bytes.as_slice()).unwrap()),
            0,
            FONT,
            &panel,
            style,
        )
        .unwrap();
        for book in [&eager, &streamed] {
            let mut scan = Search::paged("café", 0).unwrap();
            while !scan.advance(book).unwrap() {}
            assert_eq!(scan.results().len(), 256);
            assert!(scan.next_batch());
            while !scan.advance(book).unwrap() {}
            let hits = scan.results();
            assert_eq!(hits.len(), 2);
            for (hit, expected) in hits.iter().zip([word, "CAFÉ"]) {
                assert_eq!(hit.start.chapter, Some(0));
                assert_eq!(
                    &text[hit.start.byte_offset as usize..hit.end as usize],
                    expected
                );
            }
            assert!(!scan.next_batch());
        }
    }
}
