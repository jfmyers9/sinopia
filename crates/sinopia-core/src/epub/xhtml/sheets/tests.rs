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
