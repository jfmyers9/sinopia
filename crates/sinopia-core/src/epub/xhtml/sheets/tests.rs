use super::*;
use crate::{
    CacheKey, Epub, Frame, Publication, ReaderCache, TextReader, TextStyle, View,
    epub::{StyleFlags as F, compatibility::archive, flags_at},
};
use alloc::{collections::BTreeMap, format};
use core::cell::RefCell;

const FONT: &[u8] = include_bytes!("../../../../tests/fixtures/LiberationSerif-Regular.ttf");
const CONTAINER: &str =
    "<container><rootfiles><rootfile full-path='OPS/book.opf'/></rootfiles></container>";
const OPF: &str = "<package><manifest>
    <item id='css' href='Style/House%20Rules.css' media-type='text/css; charset=UTF-8'/>
    <item id='doc' href='Text/doc.xhtml' media-type='application/xhtml+xml'/>
    </manifest><spine><itemref idref='doc'/></spine></package>";
const LINK: &str = "<link rel='stylesheet' type='text/css' href='../Style/House%20Rules.css'/>";
const CSS: &str = ".lead {font-weight: 700; font-style:italic; text-align:center;}";
const BODY: &str = "<p class='lead'>First sentence.</p><p>Second sentence.</p>";

fn fixture(head: &str, css: &str, body: &str) -> Vec<u8> {
    let html = format!("<html><head>{head}</head><body>{body}</body></html>");
    archive(&[
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("OPS/book.opf", OPF.as_bytes()),
        ("OPS/Text/doc.xhtml", html.as_bytes()),
        ("OPS/Style/House Rules.css", css.as_bytes()),
        ("OPS/Style/unlisted.css", CSS.as_bytes()),
    ])
}

#[derive(Default, Clone)]
struct Cache(Rc<RefCell<BTreeMap<CacheKey, Vec<u8>>>>);

impl ReaderCache for Cache {
    fn load(&self, key: CacheKey) -> Option<Vec<u8>> {
        self.0.borrow().get(&key).cloned()
    }
    fn store(&self, key: CacheKey, record: &[u8]) {
        self.0.borrow_mut().insert(key, record.to_vec());
    }
}

fn pixels(source: &[u8], cache: Cache) -> (BookId, Vec<u8>) {
    let mut frame = Frame::new(480, 800, 384000).unwrap();
    let book = Publication::open(source).unwrap().with_cache(cache);
    let id = book.book_id();
    let style = TextStyle::new(24);
    let reader = TextReader::from_publication(book.into(), 0, FONT, &frame, style).unwrap();
    let eager =
        TextReader::from_epub(Epub::load(source).unwrap().into(), FONT, &frame, style).unwrap();
    assert_eq!(reader.page_text(), "First sentence.\n\nSecond sentence.\n");
    assert_eq!(reader.position(), eager.position());
    assert_eq!(reader.page_text(), eager.page_text());
    reader.render(&mut frame);
    let pixels = frame.pixels().to_vec();
    eager.render(&mut frame);
    assert!(frame.pixels() == pixels);
    (id, pixels)
}

#[test]
fn linked_embedded_and_inline_style_render_the_same_without_reusing_stale_cache() {
    let cache = Cache::default();
    let linked = fixture(LINK, CSS, BODY);
    let (id, styled) = pixels(&linked, cache.clone());
    assert!(!cache.0.borrow().is_empty());
    let (_, warm) = pixels(&linked, cache.clone());
    assert!(warm == styled);
    let (same_id, plain) = pixels(&fixture(LINK, "", BODY), cache.clone());
    assert_eq!(id, same_id);
    assert!(plain != styled);
    let (_, embedded) = pixels(
        &fixture(&format!("<style>{CSS}</style>"), "", BODY),
        cache.clone(),
    );
    let markup = BODY.replace(
        "class='lead'",
        "style='font-weight:700;font-style:italic;text-align:center'",
    );
    let (_, inline) = pixels(&fixture("", "", &markup), cache);
    assert!(embedded == styled && inline == styled);
}

#[test]
fn cascades_per_property_across_sheet_boundaries_and_xml_blocks() {
    let css = "@charset 'utf-8'; /* .lead{font-weight:normal} */ p, .other {text-align: right}
    .lead.extra {text-align:center} p.lead { text-align:left }
    #word { font-style: normal; font-weight: normal !important }
    .note {font-style:italic!important;vertical-align:super}";
    let head = format!(
        "<style>p {{font-style:italic}}</style>{LINK}<style><![CDATA[{}
        #word {{font-style:italic}} .note {{vertical-align:sub}}]]></style>",
        " ".repeat(4800)
    );
    let body = "<p class='lead extra'>A<span id='word' style='font-weight:bold'>B</span><span class='note' style='font-style:normal;vertical-align:baseline'>C</span><span class='note'>D</span></p><p>E</p>";
    let source = fixture(&head, css, body);
    let eager = Epub::load(&source).unwrap();
    let streamed = Publication::open(source.as_slice())
        .unwrap()
        .open_chapter(0)
        .unwrap()
        .unwrap();
    assert_eq!(streamed.text(), "ABCD\n\nE\n");
    assert_eq!(streamed.text(), eager.text());
    let italic = F::ITALIC.union(F::CENTER);
    for (i, expected) in [
        (0, italic),
        (1, italic),
        (2, italic),
        (3, italic.union(F::SUB)),
        (6, F::ITALIC.union(F::RIGHT)),
    ] {
        assert_eq!(flags_at(&streamed.output.spans, i), expected, "{i}");
        assert_eq!(eager.flags_at(i), expected);
    }
}

#[test]
fn unrelated_or_unsafe_css_never_applies() {
    for head in [
        "",
        "<link rel='stylesheet' href='../Style/unlisted.css'/>",
        "<link rel='stylesheet' href='https://example.invalid/House%20Rules.css'/>",
        "<link rel='stylesheet' media='print' href='../Style/House%20Rules.css'/>",
        "<style>p:hover, .other .lead {font-style:italic} @media print { p {font-weight:700} }
        p {background:url(';font-style:italic;');font-family:';font-weight:bold;'}</style>",
    ] {
        let source = fixture(head, CSS, BODY);
        let book = Publication::open(source.as_slice()).unwrap();
        let chapter = book.open_chapter(0).unwrap().unwrap();
        assert!(chapter.output.spans.is_empty(), "{head}");
    }
}

#[test]
fn constrained_styles_fall_back_to_text_and_leave_spine_budget_intact() {
    let limits = EpubLimits::embedded();
    let capped = fixture(
        LINK,
        &format!("{}{}", ".x {font-style:italic}".repeat(64), CSS),
        BODY,
    );
    let book = Publication::with_limits(capped.as_slice(), limits).unwrap();
    let (_, rules) = &book.styles.sheets[0];
    assert_eq!(rules.len(), 64);
    // Bound selector working storage. Excludes source buffers, compiled
    // binary, XML stack, output spans, allocator and host caches.
    let retained = rules.capacity() * size_of::<Rule>()
        + rules.iter().map(|r| r.selector.capacity()).sum::<usize>();
    assert!(retained <= 8192);
    assert!(
        book.open_chapter(0)
            .unwrap()
            .unwrap()
            .output
            .spans
            .is_empty()
    );
    let oversized = fixture(LINK, &format!("{}{}", CSS, " ".repeat(8192)), BODY);
    let book = Publication::with_limits(oversized.as_slice(), limits).unwrap();
    assert!(book.styles.sheets.is_empty());
    let bytes = fixture(LINK, CSS, BODY);
    let exact = EpubLimits {
        total_metadata_bytes: CONTAINER.len() + OPF.len(),
        ..limits
    };
    let book = Publication::with_limits(bytes.as_slice(), exact).unwrap();
    assert!(book.styles.sheets.is_empty());
    let chapter = book.open_chapter(0).unwrap().unwrap();
    assert!(chapter.output.spans.is_empty());
    assert_eq!(chapter.text(), "First sentence.\n\nSecond sentence.\n");
}

// Inspect the cascade before it changes the flow. The decoder consumes
// both edges and the indent as the first visible scalar is emitted.
fn blocks(head: &str, css: &str, body: &str) -> Vec<(Option<u8>, u8, u8)> {
    use crate::epub::{xhtml::styles::Styles, xml::walk};
    let source = fixture(head, css, body);
    let book = Publication::with_limits(source.as_slice(), EpubLimits::embedded()).unwrap();
    let html = format!("<html><head>{head}</head><body>{body}</body></html>");
    let mut sheet = Sheet::default();
    let mut styles = Styles::default();
    let mut out = Vec::new();
    walk(&html, |event| {
        sheet.head(&event, &book.styles, "OPS/Text/doc.xhtml");
        match event {
            Event::Open(tag) => styles.open(&tag, &sheet)?,
            Event::Close(_) => styles.close(),
            Event::Text("x") => out.push((styles.indent(), styles.before(), styles.after())),
            _ => {}
        }
        Ok(())
    })
    .unwrap();
    out
}

#[test]
fn cascade_block_edges_and_inherit_only_indent() {
    let css = "body {text-indent:1.5em} .lead { margin: 5pt 2% 6pt auto; padding-top: 1px }
               p.lead {margin-bottom: 13px !important} #nested { text-indent:.75rem }";
    let head = format!("{LINK}<style>.lead {{ margin-top: 4px; padding-bottom:2px }}</style>");
    let body = "<p>x</p><p class='lead' id='nested' style='margin:3px auto; text-indent:0'>x<em style='margin:5em'>x</em>x</p><p id='nested'>x</p><p>x</p>";
    assert_eq!(
        blocks(&head, css, body),
        [
            (Some(152), 0, 0),
            (Some(0), 4, 15),
            (Some(0), 0, 0),
            (Some(0), 4, 15),
            (Some(140), 0, 0),
            (Some(152), 0, 0),
        ]
    );
    assert_eq!(
        blocks(LINK, css, "<p class='lead'>x</p>"),
        [(Some(152), 8, 13)]
    );
}

#[test]
fn css_block_shorthands_and_compact_units() {
    let body = "<p>x</p>
        <p style='margin:1px 2px; padding:2pt'>x</p>
        <p style='margin:0.5em 0 1em; padding-block:0.5em .25em'>x</p>
        <p style='MARGIN-BLOCK-START:1EM; margin-block-end:1px; padding-block-end:4px'>x</p>
        <p style='margin-top:2em!important; margin:1em; margin-bottom:0!important; padding-bottom:0px; text-indent:-0pt'>x</p>
        <p style='margin-block: 8rem 900px; padding:999999999999999em 0 888px; text-indent:+1.25em'>x</p>";
    assert_eq!(
        blocks("", "", body),
        [
            (None, 0, 0),
            (None, 4, 4),
            (None, 144, 148),
            (None, 144, 5),
            (Some(0), 160, 0),
            (Some(148), 254, 127),
        ]
    );
}

#[test]
fn invalid_lengths_never_partially_replace_valid_geometry() {
    let css = "p {margin:12px 0 7px; text-indent:1em}";
    for bad in [
        "margin:1px invalid 3px",
        "padding:1em auto",
        "padding:10px 0 1px 0 1px",
        "margin-top:-1em",
        "margin:1em 0 2px ?",
        "margin-block:1px 2px 3px",
        "text-indent:1",
        "text-indent:1.em",
        "text-indent:1.2.3em",
        "text-indent:10%",
        "text-indent:1e12em",
        "text-indent:NaNpx",
        "text-indent:여px",
        "text-indent:em",
        "text-indent:+",
        "text-indent:0.000001",
    ] {
        assert_eq!(
            blocks(LINK, css, &format!("<p style='{bad}'>x</p>")),
            [(Some(144), 12, 7)],
            "{bad}"
        );
    }
}

#[test]
fn spacing_changes_only_the_cache_identity() {
    let ids = |rule| {
        let bytes = fixture(LINK, rule, BODY);
        let book = Publication::open(bytes.as_slice()).unwrap();
        (book.book_id(), book.cache_id())
    };
    let original = ids("p {text-indent:1em}");
    for rule in [
        "p {text-indent:0}",
        "p {text-indent:1em; margin-top:2em}",
        "p {text-indent:1em!important}",
    ] {
        let changed = ids(rule);
        assert_eq!(original.0, changed.0);
        assert_ne!(original.1, changed.1);
    }
}
