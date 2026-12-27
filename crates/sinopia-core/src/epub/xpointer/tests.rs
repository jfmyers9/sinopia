use super::*;
use crate::{Frame, Input, Publication, TextReader, TextStyle};
use alloc::{format, rc::Rc};

const SAMPLE: &[u8] = include_bytes!("../../../tests/fixtures/the-tide-clock.epub");
const FONT: &[u8] = include_bytes!("../../../tests/fixtures/LiberationSerif-Regular.ttf");

fn at(chapter: u32, byte_offset: u64) -> ReadingPosition {
    ReadingPosition {
        chapter: Some(chapter),
        byte_offset,
    }
}

fn round_trip(epub: &[u8], position: ReadingPosition, pointer: &str) {
    assert_eq!(
        encode(epub, position).as_deref(),
        Some(pointer),
        "{position:?}"
    );
    assert_eq!(resolve(epub, pointer), Some(position), "{pointer}");
}

#[test]
fn synthetic_passages_match_the_actual_epub() {
    // The 19 synthetic.tsv rows, kept local for packaged crate tests.
    let book = Publication::open(SAMPLE).unwrap();
    for (chapter, byte, pointer, excerpt) in [
        (
            0,
            0,
            "/body/DocFragment[2]/body/h1/text().0",
            "The Harbour Bell",
        ),
        (
            0,
            18,
            "/body/DocFragment[2]/body/p[1]/text()[1].0",
            "At half past six on the morning the sea went missing,",
        ),
        (
            0,
            54,
            "/body/DocFragment[2]/body/p[1]/em/text().0",
            "sea went missing, Nell was in the clock tower",
        ),
        (
            0,
            55,
            "/body[1]/DocFragment[2]/body[1]/p[1]/em[1]/text()[1].1",
            "ea went missing,",
        ),
        (
            0,
            58,
            "/body/DocFragment[2]/body/p[1]/text()[2].1",
            "went missing, Nell was in the clock tower",
        ),
        (
            0,
            334,
            "/body/DocFragment[2]/body/p[2]/text().0",
            "Nine was the signal for a ship in trouble.",
        ),
        (0, 638, "/body/DocFragment[2]/body/p[3]/text().196", "on."),
        (0, 640, "/body/DocFragment[2]/body/p[3]/text().198", "."),
        (
            1,
            0,
            "/body[1]/DocFragment[3]/body[1]/h1[1]/text()[1].0",
            "The Green Buoy",
        ),
        (
            1,
            16,
            "/body/DocFragment[3]/body/p[1]/text().0",
            "“Dad,” she called down the stairs.",
        ),
        (
            1,
            58,
            "/body/DocFragment[3]/body/p[1]/text().36",
            "How far out does the tide go in September?”",
        ),
        (
            1,
            124,
            "/body/DocFragment[3]/body/p[2]/text().17",
            "the green buoy.”",
        ),
        (
            1,
            161,
            "/body/DocFragment[3]/body/p[3]/text().13",
            "the green buoy?”",
        ),
        (
            1,
            439,
            "/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25",
            "need the other key.”",
        ),
        (
            1,
            797,
            "/body/DocFragment[3]/body/p[6]/text().334",
            "street.",
        ),
        (
            2,
            0,
            "/body/DocFragment[4]/body/h1/text().0",
            "The Other Key",
        ),
        (
            2,
            185,
            "/body/DocFragment[4]/body/p[3]/text().19",
            "sea again.",
        ),
        (
            2,
            439,
            "/body[1]/DocFragment[4]/body[1]/p[4]/text()[1].22",
            "we ought to wait for the post.”",
        ),
        (2, 469, "/body/DocFragment[4]/body/p[4]/text().52", "”"),
    ] {
        let expected = at(chapter, byte);
        assert_eq!(resolve(SAMPLE, pointer), Some(expected), "{pointer}");
        let encoded = encode(SAMPLE, expected).unwrap();
        assert_eq!(resolve(SAMPLE, &encoded), Some(expected), "{encoded}");
        let section = book.open_chapter(chapter as usize).unwrap().unwrap();
        assert!(section.text()[byte as usize..].starts_with(excerpt));
    }
}

#[test]
fn indexed_page_starts_and_inline_nodes_are_exact() {
    let book = Publication::open(SAMPLE).unwrap();
    for (chapter, byte, pointer, excerpt) in [
        (
            0,
            54,
            "/body[1]/DocFragment[2]/body[1]/p[1]/em[1]/text()[1].0",
            "sea went",
        ),
        (
            0,
            57,
            "/body[1]/DocFragment[2]/body[1]/p[1]/text()[2].0",
            " went",
        ),
        // Waveshare Next.
        (
            0,
            519,
            "/body[1]/DocFragment[2]/body[1]/p[3]/text()[1].77",
            "been, a narrow road",
        ),
        // Independent crengine 3bf141c8 observation. A requested passage
        // and a page beginning in the same paragraph are distinct.
        (
            1,
            439,
            "/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25",
            "need the other key.”",
        ),
        (
            1,
            448,
            "/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].34",
            "other key.”",
        ),
    ] {
        round_trip(SAMPLE, at(chapter, byte), pointer);
        let section = book.open_chapter(chapter as usize).unwrap().unwrap();
        assert!(section.text()[byte as usize..].starts_with(excerpt));
    }
}

#[test]
fn real_turns_across_chapters_keep_their_source() {
    let book = Rc::new(Publication::open(SAMPLE).unwrap());
    for (width, height) in [(480, 800), (800, 480)] {
        let frame = Frame::new(width, height, 384000).unwrap();
        let mut reader =
            TextReader::from_publication(book.clone(), 0, FONT, &frame, TextStyle::new(30))
                .unwrap();
        let mut pages = 0;
        loop {
            let pos = reader.position();
            let path = encode(SAMPLE, pos).unwrap();
            assert_eq!(resolve(SAMPLE, &path), Some(pos));
            pages += 1;
            if !reader.try_turn(Input::Next).unwrap() {
                break;
            }
        }
        assert_eq!(reader.position().chapter, Some(2));
        assert!(pages > 3);
    }
}

#[test]
fn every_sample_byte_is_classified_without_snapping() {
    let book = Publication::open(SAMPLE).unwrap();
    let mut mapped = [0; 3];
    let mut generated = 0;
    let mut continuation = 0;
    for (chapter, count) in mapped.iter_mut().enumerate() {
        let section = book.open_chapter(chapter).unwrap().unwrap();
        let text = section.text();
        for (i, b) in text.bytes().enumerate() {
            let pos = at(chapter as u32, i as u64);
            let path = encode(SAMPLE, pos);
            if !text.is_char_boundary(i) {
                assert!(path.is_none());
                continuation += 1;
            } else if b == b'\n' {
                assert!(path.is_none());
                generated += 1;
            } else {
                let path = path.unwrap_or_else(|| panic!("missed {pos:?}"));
                assert_eq!(resolve(SAMPLE, &path), Some(pos), "{path}");
                *count += 1;
            }
        }
        assert!(encode(SAMPLE, at(chapter as u32, text.len() as u64)).is_none());
    }
    assert_eq!(mapped, [635, 764, 452]);
    assert_eq!((generated, continuation), (29, 40));
}

#[test]
fn malformed_non_linear_ambiguous_and_out_of_range_are_not_guessed() {
    for path in [
        "/body/DocFragment[1]/body/h1/text().0",
        "/body/DocFragment[5]/body/h1/text().0",
        "/body/DocFragment/body/h1/text().0",
        "/body/DocFragment[2]/body/p/text()[1].0",
        "/body/DocFragment[2]/body/p[1]/text().0",
        "/body/DocFragment[2]/body/p[1]/em/text().3",
        "/body/DocFragment[2]/body/p[3]/text().199",
        "/body/DocFragment[2]/body/p[0]/text().0",
        "/body/DocFragment[2]/body/p[01]/text().0",
        "/body/DocFragment[2]/body/h1/text().00",
        "/body/DocFragment[2]/body/h1/text().1.0",
        "/body/DocFragment[2]/body/h1/text().+1",
        "/body/DocFragment[2]/body/h1/text().18446744073709551616",
        "/body/DocFragment[2]/body/h1/text().1/",
    ] {
        assert!(resolve(SAMPLE, path).is_none(), "{path}");
    }
    assert!(resolve(SAMPLE, &"/body".repeat(MAX_PATH)).is_none());
    assert!(encode(SAMPLE, at(3, 0)).is_none());
    assert!(encode(SAMPLE, at(0, u64::MAX)).is_none());
    assert!(
        encode(
            SAMPLE,
            ReadingPosition {
                chapter: None,
                byte_offset: 0
            }
        )
        .is_none()
    );
}

// Tiny stored ZIPs exercise the public API and CRC checks without a host ZIP
// dependency. Only test inputs are built in memory.
fn fixture(body: &str, before: &str) -> Vec<u8> {
    let opf = format!(
        "<package><manifest><item id='c' href='c.xhtml' media-type='application/xhtml+xml'/></manifest><spine>{before}<itemref idref='c'/></spine></package>"
    );
    let html = format!("<html><body>{body}</body></html>");
    let mut file = Vec::new();
    let mut directory = Vec::new();
    for (name, data) in [
        (
            "META-INF/container.xml",
            "<container><rootfiles><rootfile full-path='book.opf'/></rootfiles></container>",
        ),
        ("book.opf", &opf),
        ("c.xhtml", &html),
    ] {
        let offset = file.len();
        file.extend_from_slice(b"PK\x03\x04\x14\0\0\0\0\0\0\0\0\0");
        file.extend(crc32fast::hash(data.as_bytes()).to_le_bytes());
        file.extend((data.len() as u32).to_le_bytes().repeat(2));
        file.extend((name.len() as u16).to_le_bytes());
        file.extend([0; 2]);
        directory.extend_from_slice(b"PK\x01\x02\x14\0");
        directory.extend_from_slice(&file[offset + 4..]);
        directory.extend([0; 10]);
        directory.extend((offset as u32).to_le_bytes());
        directory.extend_from_slice(name.as_bytes());
        file.extend_from_slice(name.as_bytes());
        file.extend_from_slice(data.as_bytes());
    }
    let start = file.len() as u32;
    file.extend_from_slice(&directory);
    file.extend_from_slice(b"PK\x05\x06\0\0\0\0\x03\0\x03\0");
    file.extend((directory.len() as u32).to_le_bytes());
    file.extend(start.to_le_bytes());
    file.extend([0; 2]);
    file
}

#[test]
fn scalar_offsets_survive_entities_inline_siblings_and_decompression_blocks() {
    let waves = "🌊".repeat(2050);
    let epub = fixture(
        &format!(
            "<p><em>X</em> and <em><b>{waves}&amp;&#x1f331;e&#x301;&nbsp;&mdash;Z</b></em> End</p>"
        ),
        "",
    );
    let section = Publication::open(epub.as_slice())
        .unwrap()
        .open_chapter(0)
        .unwrap()
        .unwrap();
    let text = format!("X and {waves}&🌱e\u{301}\u{a0}—Z End\n");
    assert_eq!(section.text(), text);
    let z = at(0, text.find('Z').unwrap() as u64);
    round_trip(
        &epub,
        z,
        "/body[1]/DocFragment[1]/body[1]/p[1]/em[2]/b[1]/text()[1].2056",
    );
    assert_eq!(
        resolve(&epub, "/body/DocFragment/body/p/em[2]/b/text().2056"),
        Some(z)
    );
    assert!(resolve(&epub, "/body/DocFragment/body/p/em/b/text().2056").is_none());
    round_trip(
        &epub,
        at(0, text.find("End").unwrap() as u64),
        "/body[1]/DocFragment[1]/body[1]/p[1]/text()[2].1",
    );
}

#[test]
fn single_line_wraps_preserve_scalar_indices_but_not_the_break_itself() {
    let epub = fixture(
        "<section><div><p>Élan\nroad &amp; 🌊\nnow\n   </p></div></section>",
        "",
    );
    let book = Publication::open(epub.as_slice()).unwrap();
    let chapter = book.open_chapter(0).unwrap().unwrap();
    let normalized = "Élan road & 🌊 now";
    assert_eq!(chapter.text(), format!("{normalized}\n"));
    for (scalar, (byte, _)) in normalized.char_indices().enumerate() {
        let position = at(0, byte as u64);
        let full =
            format!("/body[1]/DocFragment[1]/body[1]/section[1]/div[1]/p[1]/text()[1].{scalar}");
        let short = format!("/body/DocFragment/body/section/div/p/text().{scalar}");
        if matches!(scalar, 4 | 13) {
            assert_eq!(encode(&epub, position), None);
            assert_eq!(resolve(&epub, &full), None);
            assert_eq!(resolve(&epub, &short), None);
        } else {
            round_trip(&epub, position, &full);
            assert_eq!(resolve(&epub, &short), Some(position));
        }
    }
    for scalar in 17..=21 {
        let pointer = format!("/body/DocFragment/body/section/div/p/text().{scalar}");
        assert_eq!(resolve(&epub, &pointer), None);
    }
}

#[test]
fn wrapped_nodes_and_trailing_indentation_cross_decoder_blocks() {
    // XML events can split immediately after the newline or in a run of
    // whitespace. Neither chunk boundary is a new text node.
    for n in [BLOCK - 16, BLOCK - 15, BLOCK - 14] {
        let prefix = "x".repeat(n);
        let path = format!("/body[1]/DocFragment[1]/body[1]/p[1]/text()[1].{}", n + 1);
        let ep = fixture(&format!("<p>{prefix}\né\n  </p>"), "");
        round_trip(&ep, at(0, (n + 1) as u64), &path);
        let ep = fixture(&format!("<p>{prefix}\n  é</p>"), "");
        assert_eq!(resolve(&ep, &path), None);
        assert_eq!(encode(&ep, at(0, (n + 1) as u64)), None);
    }
}

#[test]
fn no_drift_through_collapsed_whitespace_indentation_or_soft_hyphens() {
    for source in [
        "one   two",
        "one\n    two",
        "one\r\ntwo",
        "one\n\ntwo",
        "one \ntwo",
        "one\n two",
        "\none two",
        "one\ttwo",
        " one two",
        "one&shy; two",
        "one&#173; two",
    ] {
        let epub = fixture(&format!("<p>{source}</p>\n  <p>safe</p>"), "");
        let book = Publication::open(epub.as_slice()).unwrap();
        assert_eq!(
            book.open_chapter(0).unwrap().unwrap().text(),
            "one two\n\nsafe\n"
        );
        for i in 0..7 {
            assert!(encode(&epub, at(0, i)).is_none(), "{source} at {i}");
            assert!(
                resolve(&epub, &format!("/body/DocFragment/body/p[1]/text().{i}")).is_none(),
                "{source} at {i}"
            );
        }
        round_trip(
            &epub,
            at(0, 9),
            "/body[1]/DocFragment[1]/body[1]/p[2]/text()[1].0",
        );
    }
    let epub = fixture("<p><em>one </em> two</p>", "");
    assert!(encode(&epub, at(0, 3)).is_none());
    assert!(resolve(&epub, "/body/DocFragment/body/p/em/text().3").is_none());
    assert!(resolve(&epub, "/body/DocFragment/body/p/text().0").is_none());
    let epub = fixture("<p>\n   <em>one</em> two</p>", "");
    assert!(encode(&epub, at(0, 4)).is_none());
    assert!(resolve(&epub, "/body/DocFragment/body/p/text()[2].1").is_none());
}

#[test]
fn generated_or_hidden_text_is_never_a_source() {
    let epub = fixture(
        "<ul><li>Hi</li></ul><p hidden=''>No</p><p><img alt='alt'/>!</p>",
        "",
    );
    let book = Publication::open(epub.as_slice()).unwrap();
    assert_eq!(
        book.open_chapter(0).unwrap().unwrap().text(),
        "• Hi\n\nalt!\n"
    );
    assert!(resolve(&epub, "/body/DocFragment/body/p[1]/text().0").is_none());
    for i in [0, 3, 6, 7, 8, 9, 10] {
        assert!(encode(&epub, at(0, i)).is_none());
    }
    round_trip(
        &epub,
        at(0, 4),
        "/body[1]/DocFragment[1]/body[1]/ul[1]/li[1]/text()[1].0",
    );
}

#[test]
fn reject_unsupported_markup_unresolved_fragments_and_damage_after_a_hit() {
    for body in [
        "<p>x&unknown;z</p>",
        "<p>x<!--split-->z</p>",
        "<p>x<![CDATA[z]]></p>",
        "<p>x</p><a></b>",
    ] {
        assert!(encode(&fixture(body, ""), at(0, 0)).is_none(), "{body}");
    }
    let epub = fixture("<!--start--><p>x</p><!--note--><p>y</p>", "");
    round_trip(
        &epub,
        at(0, 3),
        "/body[1]/DocFragment[1]/body[1]/p[2]/text()[1].0",
    );
    let epub = fixture("<p>x</p>", "<itemref idref='missing' linear='no'/>");
    assert!(encode(&epub, at(0, 0)).is_none());
    let mut epub = fixture("<p>start</p><p>end</p>", "");
    let i = epub.windows(3).position(|w| w == b"end").unwrap();
    epub[i] = b'E';
    assert!(resolve(&epub, "/body/DocFragment/body/p[1]/text().0").is_none());
}

#[test]
fn depth_distinct_children_and_generated_path_are_bounded() {
    for (name, depth) in [("a", MAX_DEPTH), ("longlonglonglonglong", 50)] {
        let doc = format!(
            "{}x{}",
            format!("<{name}>").repeat(depth),
            format!("</{name}>").repeat(depth)
        );
        assert!(encode(&fixture(&doc, ""), at(0, 0)).is_none());
    }
    let mut doc = String::from("<p>x</p>");
    for n in 0..64 {
        write!(doc, "<s{n}/>").unwrap();
    }
    assert!(encode(&fixture(&doc, ""), at(0, 0)).is_none());
}

#[test]
fn seekable_limits_separate_the_chapter_from_metadata_and_check_even_after_a_hit() {
    use core::cell::Cell;
    let limits = EpubLimits {
        collected_chapter_bytes: 0,
        ..EpubLimits::embedded()
    };
    let bytes = fixture(
        &format!("<p>begin</p><p>{}</p>", "a".repeat(600 * 1024)),
        "",
    );
    let sd = bytes.as_slice();
    let pointer = "/body[1]/DocFragment[1]/body[1]/p[1]/text()[1].0";
    assert_eq!(
        encode_at(&sd, at(0, 0), limits, || false)
            .unwrap()
            .as_deref(),
        Some(pointer)
    );
    assert_eq!(
        resolve_at(&sd, pointer, limits, || false),
        Ok(Some(at(0, 0)))
    );
    for too_small in [
        EpubLimits {
            chapter_bytes: 512 * 1024,
            ..limits
        },
        EpubLimits {
            total_metadata_bytes: 64,
            ..limits
        },
        EpubLimits {
            archive_entries: 2,
            ..limits
        },
        EpubLimits {
            spine_items: 0,
            ..limits
        },
    ] {
        assert_eq!(
            resolve_at(&sd, pointer, too_small, || false),
            Err(EpubError::Limit)
        );
        assert_eq!(
            encode_at(&sd, at(0, 0), too_small, || false),
            Err(EpubError::Limit)
        );
    }
    let polls = Cell::new(0);
    let cancel = || {
        polls.set(polls.get() + 1);
        polls.get() >= 200
    };
    assert!(matches!(
        resolve_at(&sd, pointer, limits, cancel),
        Err(EpubError::Storage(_))
    ));
    assert_eq!(polls.get(), 200);
    polls.set(0);
    assert!(matches!(
        encode_at(&sd, at(0, 0), limits, cancel),
        Err(EpubError::Storage(_))
    ));
    assert_eq!(polls.get(), 200);
}

#[test]
fn rich_formatting_keeps_source_offsets_exact_and_excludes_generated_markers() {
    let epub = fixture(
        "<ol start='5'><li>Alpha<ul><li>Nested</li></ul></li><li>Beta</li></ol>\
         <hr/>\
         <blockquote><p align='right'>Quoted <strong style='font-style:italic'>bold</strong> <sup>text</sup></p></blockquote>\
         <dl><dt>Term</dt><dd>Desc</dd></dl>",
        "",
    );
    let section = Publication::open(epub.as_slice())
        .unwrap()
        .open_chapter(0)
        .unwrap()
        .unwrap();
    let text = section.text();
    assert_eq!(
        text,
        "5. Alpha\n  • Nested\n6. Beta\n\n* * *\n\nQuoted bold text\n\nTerm\n  Desc\n"
    );

    // Generated markers ("5. ", "  • ", "6. ", "* * *", "  ") never encode as source positions.
    for marker in ["5. ", "  • ", "6. ", "* * *", "  Desc"] {
        let start = text.find(marker).unwrap();
        let generated_len = if marker == "  Desc" { 2 } else { marker.len() };
        for i in start..start + generated_len {
            assert!(
                encode(&epub, at(0, i as u64)).is_none(),
                "generated byte {i} in {marker:?} must not encode"
            );
        }
    }

    for (needle, pointer) in [
        (
            "Alpha",
            "/body[1]/DocFragment[1]/body[1]/ol[1]/li[1]/text()[1].0",
        ),
        (
            "Nested",
            "/body[1]/DocFragment[1]/body[1]/ol[1]/li[1]/ul[1]/li[1]/text()[1].0",
        ),
        (
            "Beta",
            "/body[1]/DocFragment[1]/body[1]/ol[1]/li[2]/text()[1].0",
        ),
        (
            "Quoted",
            "/body[1]/DocFragment[1]/body[1]/blockquote[1]/p[1]/text()[1].0",
        ),
        (
            "bold",
            "/body[1]/DocFragment[1]/body[1]/blockquote[1]/p[1]/strong[1]/text()[1].0",
        ),
        (
            "text",
            "/body[1]/DocFragment[1]/body[1]/blockquote[1]/p[1]/sup[1]/text()[1].0",
        ),
        (
            "Term",
            "/body[1]/DocFragment[1]/body[1]/dl[1]/dt[1]/text()[1].0",
        ),
        (
            "Desc",
            "/body[1]/DocFragment[1]/body[1]/dl[1]/dd[1]/text()[1].0",
        ),
    ] {
        let byte = text.find(needle).unwrap() as u64;
        round_trip(&epub, at(0, byte), pointer);
    }
}
