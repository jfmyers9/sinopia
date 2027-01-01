mod boundary;
pub(super) mod sheets;
mod styles;
use super::{
    EpubError, Result,
    xml::{Event, walk},
};
use alloc::{string::String, vec::Vec};
use core::ops::Range;

/// Compact bitflags for block and inline text styles.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct StyleFlags(u32);

impl StyleFlags {
    pub const NONE: Self = Self(0);
    pub const HEADING: Self = Self(1 << 0);
    pub const BLOCKQUOTE: Self = Self(1 << 1);
    pub const ITALIC: Self = Self(1 << 2);
    pub const BOLD: Self = Self(1 << 3);
    pub const CENTER: Self = Self(1 << 4);

    pub const RIGHT: Self = Self(1 << 5);
    pub const SUPER: Self = Self(1 << 6);
    pub const SUB: Self = Self(1 << 7);
    const ALIGN: Self = Self::CENTER.union(Self::RIGHT);
    pub const SCRIPT: Self = Self::SUPER.union(Self::SUB);

    fn set(&mut self, mask: Self, flags: Self) {
        self.0 = (self.0 & !mask.0) | flags.0;
    }

    // Store block geometry on the first scalar of the block only. These
    // bits fit the existing alignment padding of StyleSpan on both targets.
    const PROSE: Self = Self(1 << 24);
    const FLUSH: Self = Self(1 << 25);
    const SCENE: Self = Self(1 << 26);

    pub const fn prose_start(self) -> bool {
        self.contains(Self::PROSE)
    }

    pub const fn flush_start(self) -> bool {
        self.contains(Self::FLUSH)
    }

    pub const fn scene_start(self) -> bool {
        self.contains(Self::SCENE)
    }

    pub const fn publisher_indent(self) -> Option<u8> {
        ((self.0 >> 8) as u8).checked_sub(1)
    }

    pub const fn space_before(self) -> u8 {
        (self.0 >> 16) as u8
    }

    pub const fn from_bits(bits: u32) -> Option<Self> {
        let flags = Self(bits);
        if bits >> 27 != 0 || flags.space_before() == 255 {
            return None;
        }
        if flags.contains(Self::ALIGN) || flags.contains(Self::SCRIPT) {
            None
        } else {
            Some(flags)
        }
    }

    pub const fn packed(self) -> u32 {
        self.0
    }

    pub const fn bits(self) -> u8 {
        self.0 as u8
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

/// Non-overlapping, sorted byte range carrying one or more style flags.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StyleSpan {
    pub range: Range<usize>,
    pub flags: StyleFlags,
}

pub(crate) fn flags_at(spans: &[StyleSpan], at: usize) -> StyleFlags {
    let i = spans.partition_point(|s| s.range.end <= at);
    spans
        .get(i)
        .filter(|s| s.range.contains(&at))
        .map_or(StyleFlags::NONE, |s| s.flags)
}

pub(crate) fn slice_spans(spans: &[StyleSpan], range: Range<usize>) -> Result<Vec<StyleSpan>> {
    let mut out = Vec::new();
    if range.is_empty() {
        return Ok(out);
    }
    let mut i = spans.partition_point(|s| s.range.end <= range.start);
    while let Some(span) = spans.get(i) {
        if span.range.start >= range.end {
            break;
        }
        let start = span.range.start.max(range.start) - range.start;
        let end = span.range.end.min(range.end) - range.start;
        if start < end {
            out.try_reserve(1).map_err(|_| EpubError::Limit)?;
            out.push(StyleSpan {
                range: start..end,
                flags: span.flags,
            });
        }
        i += 1;
    }
    Ok(out)
}

#[derive(Default)]
pub(super) struct Output {
    pub text: String,
    pub spans: Vec<StyleSpan>,
}

const MAX_LIST_DEPTH: usize = 16;

#[derive(Clone, Copy, Default)]
struct ListState {
    ordered: bool,
    next: i32,
}

#[derive(Clone, Copy)]
enum Prefix {
    Bullet(u8),
    Ordered { indent: u8, number: i32 },
    Indent(u8),
}

// Delay separators until the next visible character. All state needed across
// fragments lives here, independently of the text already sent to layout.
#[derive(Default)]
pub(super) struct Flow {
    gap: usize,
    boundary: boundary::Boundary,
    first: StyleFlags,
    space: bool,
    space_flags: StyleFlags,
    prefix: Option<Prefix>,
    lists: [ListState; MAX_LIST_DEPTH],
    list_depth: usize,
    pre: usize,
    last: Option<char>,
    body: bool,
    seen_body: bool,
    hidden: usize,
    heading: bool,
    heading_started: bool,
    heading_count: usize,
    blockquote: usize,
    blockquote_started: bool,
    styles: styles::Styles,
    sheet: sheets::Sheet,
    after_dd: bool,
    name: String,
    name_complete: bool,
    title: String,
    in_title: bool,
}

impl Flow {
    #[cfg(any(feature = "sync", feature = "references"))]
    pub(super) fn visible(&self) -> bool {
        self.body && self.hidden == 0
    }

    // A single, deferred ASCII space with a visible left neighbour.
    // Mapping must also check that the next emission keeps this space.
    #[cfg(feature = "sync")]
    pub(super) fn source_space(&self) -> bool {
        self.pre == 0
            && !self.space
            && self.gap == 0
            && self.last.is_some_and(|c| !matches!(c, ' ' | '\n'))
    }

    fn block(&mut self, lines: usize) {
        self.gap = self.gap.max(lines);
        self.space = false;
        self.space_flags = StyleFlags::NONE;
    }

    fn sep_flags(&self, inline: StyleFlags) -> StyleFlags {
        let mut flags = inline;
        if self.heading && self.heading_started {
            flags = flags.union(StyleFlags::HEADING);
        }
        if self.blockquote > 0 && self.blockquote_started {
            flags = flags.union(StyleFlags::BLOCKQUOTE);
        }
        flags
    }

    fn emit_raw(&mut self, out: &mut Output, ch: char, flags: StyleFlags) -> Result<()> {
        let flags = flags.union(core::mem::take(&mut self.first));
        let at = out.text.len();
        out.text.push(ch);
        self.last = Some(ch);
        if flags.contains(StyleFlags::HEADING) && !self.name_complete && self.name.len() < 640 {
            self.name.push(ch);
        }
        push_span(out, at, out.text.len(), flags)
    }

    fn flush_separators(&mut self, out: &mut Output, next_inline: StyleFlags) -> Result<()> {
        let start = self.last.is_none() || self.gap > 0;
        let first = if start {
            self.boundary.take(self.gap, self.last.is_some())
        } else {
            StyleFlags::NONE
        };
        if let Some(last) = self.last {
            if self.gap > 0 {
                let flags = self.sep_flags(StyleFlags::NONE);
                for _ in 0..self.gap {
                    self.emit_raw(out, '\n', flags)?;
                }
            } else if self.space && !matches!(last, ' ' | '\n') {
                let inline = self.space_flags.intersection(next_inline);
                let flags = self.sep_flags(inline);
                self.emit_raw(out, ' ', flags)?;
            }
        }
        self.space = false;
        self.space_flags = StyleFlags::NONE;
        self.gap = 0;
        self.first = first;
        Ok(())
    }

    fn emit_prefix(&mut self, out: &mut Output) -> Result<()> {
        let Some(prefix) = self.prefix.take() else {
            return Ok(());
        };
        let mut flags = self.styles.current.intersection(StyleFlags::ALIGN);
        if self.heading {
            self.heading_started = true;
            flags = flags.union(StyleFlags::HEADING);
        }
        if self.blockquote > 0 {
            self.blockquote_started = true;
            flags = flags.union(StyleFlags::BLOCKQUOTE);
        }
        let indent = match prefix {
            Prefix::Bullet(n) | Prefix::Ordered { indent: n, .. } | Prefix::Indent(n) => {
                usize::from(n.min(4)) * 2
            }
        };
        for _ in 0..indent {
            self.emit_raw(out, ' ', flags)?;
        }
        match prefix {
            Prefix::Bullet(_) => {
                self.emit_raw(out, '•', flags)?;
                self.emit_raw(out, ' ', flags)?;
            }
            Prefix::Ordered { number, .. } => {
                let mut buf = [0u8; 16];
                for &b in format_i32(number, &mut buf) {
                    self.emit_raw(out, b as char, flags)?;
                }
                self.emit_raw(out, '.', flags)?;
                self.emit_raw(out, ' ', flags)?;
            }
            Prefix::Indent(_) => {}
        }
        Ok(())
    }

    fn emit_rule(&mut self, out: &mut Output) -> Result<()> {
        self.prefix = None;
        self.flush_separators(out, StyleFlags::NONE)?;
        let mut flags = StyleFlags::CENTER;
        if self.blockquote > 0 {
            self.blockquote_started = true;
            flags = flags.union(StyleFlags::BLOCKQUOTE);
        }
        for ch in "* * *".chars() {
            self.emit_raw(out, ch, flags)?;
        }
        Ok(())
    }

    fn push(&mut self, out: &mut Output, text: &str) -> Result<()> {
        let inline = self.styles.current;
        for ch in text.chars() {
            if ch == '\u{ad}' {
                continue;
            }
            if self.pre == 0 && ch.is_ascii_whitespace() {
                if !self.space {
                    self.space = true;
                    self.space_flags = inline;
                } else {
                    self.space_flags = self.space_flags.intersection(inline);
                }
                continue;
            }
            self.flush_separators(out, inline)?;
            self.emit_prefix(out)?;
            let mut flags = inline;
            if self.heading && (self.heading_started || !ch.is_whitespace()) {
                self.heading_started = true;
                flags = flags.union(StyleFlags::HEADING);
            }
            if self.blockquote > 0 && (self.blockquote_started || !ch.is_whitespace()) {
                self.blockquote_started = true;
                flags = flags.union(StyleFlags::BLOCKQUOTE);
            }
            self.emit_raw(out, ch, flags)?;
        }
        Ok(())
    }

    pub fn styled(
        &mut self,
        out: &mut Output,
        event: Event<'_, '_>,
        sheets: &sheets::Catalogue,
        path: &str,
    ) -> Result<()> {
        if !self.seen_body {
            self.sheet.head(&event, sheets, path);
        }
        self.event(out, event)
    }

    pub fn event(&mut self, out: &mut Output, event: Event<'_, '_>) -> Result<()> {
        match event {
            Event::Open(_) if self.hidden > 0 => self.hidden += 1,
            Event::Close(_) if self.hidden > 0 => self.hidden -= 1,
            Event::Text(_) if self.hidden > 0 => {}
            Event::Open(tag) if tag.name == "body" => {
                if self.seen_body {
                    return Err(EpubError::Xml);
                }
                self.styles.open(&tag, &self.sheet)?;
                self.body = true;
                self.seen_body = true;
            }
            Event::Close("body") => {
                self.styles.close();
                self.body = false;
            }
            Event::Open(tag) if !self.body => {
                self.in_title = tag.parent == "head" && tag.name == "title"
            }
            Event::Close("title") if !self.body => self.in_title = false,
            Event::Text(s) if !self.body && self.in_title => {
                let s = if self.title.is_empty() {
                    s.trim_start()
                } else {
                    s
                };
                self.title
                    .extend(s.chars().take(640usize.saturating_sub(self.title.len())));
            }
            _ if !self.body => {}
            Event::Open(tag) => {
                if matches!(
                    tag.name,
                    "script" | "style" | "svg" | "template" | "noscript" | "rt" | "rp"
                ) || tag.attr("hidden").is_some()
                    || tag.attr("aria-hidden") == Some("true")
                {
                    self.hidden = 1;
                    return Ok(());
                }
                self.styles.open(&tag, &self.sheet)?;
                if spacing(tag.name) != 0 {
                    self.boundary
                        .open(tag.name, &self.styles, self.last.is_some());
                }
                if matches!(tag.name, "ul" | "ol") {
                    self.block(if self.list_depth == 0 { 2 } else { 1 });
                } else if tag.name == "dt" {
                    self.block(if self.after_dd { 2 } else { 1 });
                    self.after_dd = false;
                } else {
                    let gap = spacing(tag.name);
                    if gap > 0 {
                        self.block(gap);
                    }
                }
                match tag.name {
                    "br" => {
                        self.boundary.hard_break();
                        self.gap += 1;
                        if self.gap > 8192 {
                            return Err(EpubError::Limit);
                        }
                    }
                    "hr" => self.emit_rule(out)?,
                    "img" => self.push(out, tag.attr("alt").unwrap_or(""))?,
                    "ul" => {
                        if self.list_depth < MAX_LIST_DEPTH {
                            self.lists[self.list_depth] = ListState {
                                ordered: false,
                                next: 0,
                            };
                        }
                        self.list_depth += 1;
                    }
                    "ol" => {
                        let start = tag
                            .attr("start")
                            .and_then(|s| s.trim().parse::<i32>().ok())
                            .unwrap_or(1);
                        if self.list_depth < MAX_LIST_DEPTH {
                            self.lists[self.list_depth] = ListState {
                                ordered: true,
                                next: start,
                            };
                        }
                        self.list_depth += 1;
                    }
                    "li" => {
                        let indent = self.list_depth.saturating_sub(1).min(u8::MAX as usize) as u8;
                        if self.list_depth > 0 && self.list_depth <= MAX_LIST_DEPTH {
                            let list = &mut self.lists[self.list_depth - 1];
                            if list.ordered {
                                if let Some(val) =
                                    tag.attr("value").and_then(|s| s.trim().parse::<i32>().ok())
                                {
                                    list.next = val;
                                }
                                let number = list.next;
                                list.next = list.next.saturating_add(1);
                                self.prefix = Some(Prefix::Ordered { indent, number });
                            } else {
                                self.prefix = Some(Prefix::Bullet(indent));
                            }
                        } else {
                            self.prefix = Some(Prefix::Bullet(indent));
                        }
                    }
                    "dd" => self.prefix = Some(Prefix::Indent(1)),
                    "dl" => self.after_dd = false,
                    "td" | "th" => {
                        if !self.space {
                            self.space = true;
                            self.space_flags = StyleFlags::NONE;
                        }
                    }
                    "pre" => self.pre += 1,
                    "blockquote" => {
                        if self.blockquote == 0 {
                            self.blockquote_started = false;
                        }
                        self.blockquote += 1;
                    }
                    h if HEADINGS.contains(&h) => {
                        self.heading = true;
                        self.heading_started = false;
                    }
                    _ => {}
                }
            }
            Event::Text(s) => self.push(out, s)?,
            Event::Close(tag) => {
                if spacing(tag) != 0 {
                    self.boundary.close(tag, &self.styles, self.last.is_some());
                }
                self.styles.close();
                if HEADINGS.contains(&tag) && self.heading {
                    if self.heading_started {
                        self.heading_count += 1;
                        if self.heading_count > 65536 {
                            return Err(EpubError::Limit);
                        }
                        self.name_complete = true;
                    }
                    self.heading = false;
                }
                match tag {
                    "pre" => self.pre = self.pre.saturating_sub(1),
                    "blockquote" => {
                        self.blockquote = self.blockquote.saturating_sub(1);
                        if self.blockquote == 0 {
                            self.blockquote_started = false;
                        }
                    }
                    "li" => self.prefix = None,
                    "dd" => {
                        self.prefix = None;
                        self.after_dd = true;
                    }
                    "dl" => self.after_dd = false,
                    "ul" | "ol" => self.list_depth = self.list_depth.saturating_sub(1),
                    _ => {}
                }
                if matches!(tag, "ul" | "ol") {
                    self.block(if self.list_depth == 0 { 2 } else { 1 });
                } else {
                    let gap = spacing(tag);
                    if gap > 0 {
                        self.block(gap);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn label(&self) -> Option<&str> {
        let text = if self.name_complete {
            self.name.as_str()
        } else {
            self.title.trim()
        };
        let end = text.char_indices().nth(160).map_or(text.len(), |(i, _)| i);
        (end != 0).then_some(&text[..end])
    }

    pub fn finish(&self) -> Result<()> {
        if !self.seen_body {
            return Err(EpubError::Xml);
        }
        Ok(())
    }
}

fn push_span(out: &mut Output, at: usize, end: usize, flags: StyleFlags) -> Result<()> {
    if flags.is_empty() || at >= end {
        return Ok(());
    }
    if let Some(span) = out.spans.last_mut()
        && span.range.end == at
        && span.flags == flags
    {
        span.range.end = end;
        return Ok(());
    }
    out.spans.try_reserve(1).map_err(|_| EpubError::Limit)?;
    out.spans.push(StyleSpan {
        range: at..end,
        flags,
    });
    Ok(())
}

fn format_i32(n: i32, buf: &mut [u8; 16]) -> &[u8] {
    let neg = n < 0;
    let mut v = n.unsigned_abs();
    let mut pos = buf.len();
    loop {
        pos -= 1;
        buf[pos] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    if neg {
        pos -= 1;
        buf[pos] = b'-';
    }
    &buf[pos..]
}

const HEADINGS: [&str; 6] = ["h1", "h2", "h3", "h4", "h5", "h6"];

fn spacing(tag: &str) -> usize {
    match tag {
        "p" | "blockquote" | "pre" | "figure" | "hr" | "ul" | "ol" | "dl" => 2,
        "div" | "section" | "article" | "header" | "footer" | "main" | "aside" | "li" | "dt"
        | "dd" | "tr" | "figcaption" | "address" => 1,
        _ if HEADINGS.contains(&tag) => 2,
        _ => 0,
    }
}

#[cfg(test)]
pub(super) fn append(
    xml: &str,
    text: &mut String,
    spans: &mut Vec<StyleSpan>,
) -> Result<Option<String>> {
    append_styled(&sheets::Catalogue::default(), "", xml, text, spans)
}

pub(super) fn append_styled(
    sheets: &sheets::Catalogue,
    path: &str,
    xml: &str,
    text: &mut String,
    spans: &mut Vec<StyleSpan>,
) -> Result<Option<String>> {
    let mut flow = Flow::default();
    let mut out = Output {
        text: core::mem::take(text),
        spans: core::mem::take(spans),
    };
    walk(xml, |event| flow.styled(&mut out, event, sheets, path))?;
    flow.finish()?;
    *text = out.text;
    *spans = out.spans;
    Ok(flow.label().map(String::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(body: &str) -> Output {
        let mut out = Output::default();
        let doc = alloc::format!("<html><body>{body}</body></html>");
        append(&doc, &mut out.text, &mut out.spans).unwrap();
        out
    }

    #[test]
    fn structural_breaks_are_distinct_without_new_position_bytes() {
        for body in [
            "<p>A</p><p> </p><p>B</p>",
            "<section><p>A</p></section><section><p>B</p></section>",
            "<p>A<br/><br/>B</p>",
        ] {
            let out = parse(body);
            assert_eq!(out.text, "A\n\nB");
            let flags = flags_at(&out.spans, 3);
            assert!(flags.scene_start() && flags.flush_start(), "{body}");
            assert_eq!(flags_at(&out.spans, 2), StyleFlags::NONE);
        }
        for body in [
            "<p>A</p><p>B</p>",
            "<p>A</p><p hidden=''/><p>B</p>",
            "<p>A<br/>B</p>",
        ] {
            assert!(parse(body).spans.is_empty(), "{body}");
        }
        let out = parse("<h2>Sea</h2><p>After</p><p>Ordinary</p>");
        assert!(flags_at(&out.spans, 5).flush_start());
        assert!(!flags_at(&out.spans, 12).flush_start());
    }

    #[test]
    fn margins_and_indent_attach_only_to_the_first_visible_scalar() {
        let out = parse(
            "<p style='margin-bottom:1em'>A</p>\
            <div style='text-indent:1.5em'><p style='margin:2em 0 4px'><em>Été</em> rose</p>\
            <p style='text-indent:0'>Next</p></div>",
        );
        assert_eq!(out.text, "A\n\nÉté rose\n\nNext");
        let start = flags_at(&out.spans, 3);
        assert!(start.contains(StyleFlags::ITALIC));
        assert_eq!(
            (start.publisher_indent(), start.space_before()),
            (Some(152), 160)
        );
        assert_eq!(flags_at(&out.spans, 5), StyleFlags::ITALIC);
        let next = flags_at(&out.spans, out.text.find("Next").unwrap());
        assert_eq!((next.publisher_indent(), next.space_before()), (Some(0), 4));
        assert_eq!(StyleFlags::from_bits(start.packed()), Some(start));
        assert_eq!(StyleFlags::from_bits(255 << 16), None);
        assert_eq!(StyleFlags::from_bits(1 << 31), None);
        assert_eq!(size_of::<StyleSpan>(), 3 * size_of::<usize>());
    }

    #[test]
    fn ordered_and_nested_lists_respect_start_value_and_depth_bounds() {
        let out = parse(
            "<p>Intro</p>\
             <ol><li>First\
               <ul><li>Sub A</li><li>Sub B</li></ul>\
             </li><li>Second</li></ol>\
             <ol start='5'><li>Five</li><li value='10'>Ten</li><li>Eleven</li></ol>\
             <ol start='-1'><li>Minus</li><li>Zero</li></ol>\
             <ol><li></li><li>After empty</li></ol>\
             <p>Done</p>",
        );
        assert_eq!(
            out.text,
            "Intro\n\n\
             1. First\n  • Sub A\n  • Sub B\n2. Second\n\n\
             5. Five\n10. Ten\n11. Eleven\n\n\
             -1. Minus\n0. Zero\n\n\
             2. After empty\n\n\
             Done"
        );

        // Deep nesting beyond MAX_LIST_DEPTH stays bounded and restores outer numbering.
        let mut deep = String::from("<ol><li>Outer 1");
        for _ in 0..20 {
            deep.push_str("<ol><li>");
        }
        deep.push_str("Deep");
        for _ in 0..20 {
            deep.push_str("</li></ol>");
        }
        deep.push_str("</li><li>Outer 2</li></ol>");
        let out = parse(&deep);
        assert!(out.text.starts_with("1. Outer 1\n"));
        assert!(out.text.contains("\n        • Deep\n"));
        assert!(out.text.ends_with("\n2. Outer 2"));
    }

    #[test]
    fn list_marker_stays_upright_when_item_starts_with_emphasis() {
        let out = parse("<ol><li><em>Important</em> note</li></ol>");
        assert_eq!(out.text, "1. Important note");
        assert!(flags_at(&out.spans, 0).flush_start());
        assert_eq!(flags_at(&out.spans, 0).bits(), 0);
        assert_eq!(flags_at(&out.spans, 3), StyleFlags::ITALIC);
        assert_eq!(
            flags_at(&out.spans, out.text.find("note").unwrap()),
            StyleFlags::NONE
        );
    }

    #[test]
    fn blockquotes_track_multi_paragraph_spans_and_separate_adjacent_quotes() {
        let out = parse(
            "<p>Before</p>\
             <blockquote><p>Line one</p><p>Line two</p></blockquote>\
             <blockquote><p>Second quote</p></blockquote>\
             <p>After</p>",
        );
        assert_eq!(
            out.text,
            "Before\n\nLine one\n\nLine two\n\nSecond quote\n\nAfter"
        );
        let one = out.text.find("Line one").unwrap();
        let mid_gap = one + "Line one\n".len();
        let two = out.text.find("Line two").unwrap();
        let between_quotes = two + "Line two\n".len();
        let second = out.text.find("Second quote").unwrap();
        let after = out.text.find("After").unwrap();

        assert_eq!(flags_at(&out.spans, 0), StyleFlags::NONE);
        // Leading blank line before blockquote is not quoted.
        assert_eq!(flags_at(&out.spans, one - 1), StyleFlags::NONE);
        assert_eq!(flags_at(&out.spans, one), StyleFlags::BLOCKQUOTE);
        // Blank line between paragraphs inside one blockquote stays quoted.
        assert_eq!(flags_at(&out.spans, mid_gap), StyleFlags::BLOCKQUOTE);
        assert_eq!(flags_at(&out.spans, two), StyleFlags::BLOCKQUOTE);
        // Blank line between two separate blockquotes breaks the bar.
        assert_eq!(flags_at(&out.spans, between_quotes), StyleFlags::NONE);
        assert_eq!(flags_at(&out.spans, second), StyleFlags::BLOCKQUOTE);
        assert_eq!(flags_at(&out.spans, after - 1), StyleFlags::NONE);
        assert_eq!(flags_at(&out.spans, after), StyleFlags::NONE);
    }

    #[test]
    fn horizontal_rules_emit_centered_scene_breaks_and_skip_hidden() {
        let out = parse(
            "<p>Scene one</p><hr/><p>Scene two</p>\
             <div hidden=''><hr/></div>\
             <blockquote><p>Quoted</p><hr/><p>Still quoted</p></blockquote>",
        );
        assert_eq!(
            out.text,
            "Scene one\n\n* * *\n\nScene two\n\nQuoted\n\n* * *\n\nStill quoted"
        );
        let first_hr = out.text.find("* * *").unwrap();
        assert_eq!(flags_at(&out.spans, first_hr), StyleFlags::CENTER);
        let second_hr = out.text.rfind("* * *").unwrap();
        assert_eq!(
            flags_at(&out.spans, second_hr),
            StyleFlags::CENTER.union(StyleFlags::BLOCKQUOTE)
        );
    }

    #[test]
    fn definition_lists_and_figcaptions_preserve_clean_block_separation() {
        let out = parse(
            "<p>Glossary</p>\
             <dl>\
               <dt>Sinopia</dt><dd>Underdrawing pigment.</dd>\
               <dt>Fresco</dt><dt>Buon fresco</dt><dd>Wet plaster mural.</dd>\
             </dl>\
             <figure><img alt='Harbour'/><figcaption>The harbour at dusk.</figcaption></figure>\
             <p>End</p>",
        );
        assert_eq!(
            out.text,
            "Glossary\n\n\
             Sinopia\n  Underdrawing pigment.\n\n\
             Fresco\nBuon fresco\n  Wet plaster mural.\n\n\
             Harbour\nThe harbour at dusk.\n\n\
             End"
        );
    }

    #[test]
    fn inline_emphasis_and_strong_spans_merge_interior_spaces_only() {
        let out = parse(
            "<p>the <em>sea and sky</em> went <strong>very <i>far</i></strong> <b>away</b></p>",
        );
        assert_eq!(out.text, "the sea and sky went very far away");
        let sea = out.text.find("sea").unwrap();
        let space_before_sea = sea - 1;
        let space_inside_em = out.text.find("and").unwrap() - 1;
        let space_after_em = out.text.find("went").unwrap() - 1;
        let very = out.text.find("very").unwrap();
        let far = out.text.find("far").unwrap();
        let away = out.text.find("away").unwrap();

        assert_eq!(flags_at(&out.spans, space_before_sea), StyleFlags::NONE);
        assert_eq!(flags_at(&out.spans, sea), StyleFlags::ITALIC);
        assert_eq!(flags_at(&out.spans, space_inside_em), StyleFlags::ITALIC);
        assert_eq!(flags_at(&out.spans, space_after_em), StyleFlags::NONE);
        assert_eq!(flags_at(&out.spans, very), StyleFlags::BOLD);
        assert_eq!(
            flags_at(&out.spans, far),
            StyleFlags::BOLD.union(StyleFlags::ITALIC)
        );
        assert_eq!(flags_at(&out.spans, away), StyleFlags::BOLD);
        // "sea and sky" is a single merged span, not split on spaces.
        assert_eq!(
            out.spans[0],
            StyleSpan {
                range: sea..sea + "sea and sky".len(),
                flags: StyleFlags::ITALIC,
            }
        );
    }

    #[test]
    fn publisher_styles_restore_inherited_settings_without_changing_text() {
        use StyleFlags as F;
        let out = parse(
            "<div style='FONT-STYLE: Oblique; text-align: center'>\
             <p align='right'>A<strong style='font-weight:normal'>B</strong>\
             <span style='font-weight:700 !important; font-weight:400'>\
             C<sub>D<sup>E</sup>F</sub>G</span>H</p>\
             <p style='text-align:left; font-style:normal'><cite>I</cite>J</p>\
             <p hidden=''><b>Hidden</b></p><p>K</p></div><p>L</p>",
        );
        assert_eq!(out.text, "ABCDEFGH\n\nIJ\n\nK\n\nL");
        let right = F::RIGHT.union(F::ITALIC);
        let heavy = right.union(F::BOLD);
        for (c, expected) in [
            ('A', right),
            ('B', right),
            ('C', heavy),
            ('D', heavy.union(F::SUB)),
            ('E', heavy.union(F::SUPER)),
            ('F', heavy.union(F::SUB)),
            ('G', heavy),
            ('H', right),
            ('I', F::ITALIC),
            ('J', F::NONE),
            ('K', F::ITALIC.union(F::CENTER)),
            ('L', F::NONE),
        ] {
            assert_eq!(
                flags_at(&out.spans, out.text.find(c).unwrap()),
                expected,
                "{c}"
            );
        }
    }

    #[test]
    fn unsupported_and_excessive_styles_leave_content_intact_and_storage_fixed() {
        let body = alloc::format!(
            "<p style='font-weight:99em'>A</p><p style='color:url(;font-style:italic;)'>B</p>\
             <p style='font-weight:bold;{}'>C</p>",
            "x".repeat(4096)
        );
        let out = parse(&body);
        assert_eq!(out.text, "A\n\nB\n\nC");
        assert!(out.spans.is_empty());
        // Inline style state only, excluding XML tokens and the output spans.
        assert!(size_of::<styles::Styles>() <= 144);
        let deep = alloc::format!("{}A{}B", "<em>".repeat(126), "</em>".repeat(126));
        let out = parse(&deep);
        assert_eq!(out.spans.len(), 1);
        assert_eq!(out.spans[0].range, 0..1);
    }
}
