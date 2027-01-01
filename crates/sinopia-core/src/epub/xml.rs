//! Convert borrowed XML tokens into matched, bounded start/text/end events.
//! Never load an external DTD or expand document-defined entities.
use super::{EpubError, Result};
use alloc::{borrow::Cow, string::String, vec::Vec};
use xmlparser::{ElementEnd, Reference, Stream, Token, Tokenizer};

pub(super) const MAX_DEPTH: usize = 128;

#[derive(Clone, Copy)]
pub(super) struct Tag<'a, 'b> {
    pub name: &'a str,
    pub parent: &'a str,
    pub(super) attrs: &'b [(&'a str, Cow<'a, str>)],
    #[cfg(feature = "references")]
    qualified: &'b [Option<Cow<'a, str>>; QUALIFIED.len()],
}

// Optional reference metadata uses a small, separate allowlist. Never
// conflate namespaced attributes with id/type or use any of the 128 slots
// available to the normalizer.
#[cfg(feature = "references")]
const QUALIFIED: [&str; 4] = ["epub:type", "xml:id", "xml:base", "xlink:href"];

impl Tag<'_, '_> {
    pub fn attr(&self, name: &str) -> Option<&str> {
        #[cfg(feature = "references")]
        if name.contains(':') {
            let index = QUALIFIED.iter().position(|&key| key == name)?;
            return self.qualified[index].as_deref();
        }
        self.attrs
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, v)| v.as_ref())
    }
}

pub(super) enum Event<'a, 'b> {
    Open(Tag<'a, 'b>),
    Text(&'b str),
    Close(&'a str),
}

pub(super) fn walk(xml: &str, mut visit: impl FnMut(Event<'_, '_>) -> Result<()>) -> Result<()> {
    let mut walker = Walker::default();
    // Exporters sometimes put a blank line before the XML declaration.
    // Fragments already consumes this prolog whitespace as a separate token.
    let xml = xml
        .trim_start_matches('\u{feff}')
        .trim_start_matches([' ', '\t', '\r', '\n']);
    walker.tokens::<false>(Tokenizer::from(xml), &mut visit)?;
    walker.finish()
}

#[derive(Default)]
struct Walker {
    stack: Vec<(String, String)>,
    name_bytes: usize,
    root: bool,
}

impl Walker {
    pub fn inside(&self) -> bool {
        !self.stack.is_empty()
    }

    pub fn tokens<const MAPPING: bool>(
        &mut self,
        tokens: Tokenizer<'_>,
        mut visit: impl FnMut(Event<'_, '_>) -> Result<()>,
    ) -> Result<()> {
        let mut attrs = Vec::new();
        let mut element = ("", "");
        #[cfg(feature = "references")]
        let mut qualified = [const { None }; QUALIFIED.len()];
        for token in tokens {
            match token.map_err(|_| EpubError::Xml)? {
                Token::ElementStart { prefix, local, .. } => {
                    element = (prefix.as_str(), local.as_str());
                    attrs.clear();
                    #[cfg(feature = "references")]
                    qualified.fill(None);
                }
                Token::Attribute {
                    prefix,
                    local,
                    value,
                    ..
                } if prefix.is_empty() => {
                    if attrs.len() >= 128 {
                        return Err(EpubError::Limit);
                    }
                    attrs.push((local.as_str(), decode(value.as_str(), MAPPING)?));
                }
                #[cfg(feature = "references")]
                Token::Attribute {
                    prefix,
                    local,
                    value,
                    ..
                } => {
                    if let Some(index) = QUALIFIED.iter().position(|name| {
                        name.split_once(':') == Some((prefix.as_str(), local.as_str()))
                    }) {
                        qualified[index] = decode(value.as_str(), false).ok();
                    }
                }
                Token::ElementEnd {
                    end: ElementEnd::Close(prefix, local),
                    ..
                } => {
                    let (p, name) = self.stack.pop().ok_or(EpubError::Xml)?;
                    self.name_bytes -= p.len() + name.len();
                    if p != prefix.as_str() || name != local.as_str() {
                        return Err(EpubError::Xml);
                    }
                    visit(Event::Close(local.as_str()))?;
                }
                Token::ElementEnd { end, .. } => {
                    if self.stack.len() >= MAX_DEPTH {
                        return Err(EpubError::Limit);
                    }
                    if self.stack.is_empty() {
                        if self.root {
                            return Err(EpubError::Xml);
                        }
                        self.root = true;
                    }
                    let parent = self.stack.last().map_or("", |(_, name)| name.as_str());
                    visit(Event::Open(Tag {
                        name: element.1,
                        parent,
                        attrs: &attrs,
                        #[cfg(feature = "references")]
                        qualified: &qualified,
                    }))?;
                    if end == ElementEnd::Empty {
                        visit(Event::Close(element.1))?;
                    } else {
                        self.name_bytes += element.0.len() + element.1.len();
                        if self.name_bytes > 8192 {
                            return Err(EpubError::Limit);
                        }
                        self.stack.push((element.0.into(), element.1.into()));
                    }
                }
                Token::Text { text } => visit(Event::Text(&decode(text.as_str(), MAPPING)?))?,
                Token::Cdata { text, .. } => visit(Event::Text(text.as_str()))?,
                Token::Comment { .. } | Token::ProcessingInstruction { .. }
                    if MAPPING && self.inside() =>
                {
                    // Signal a possible DOM split without adding visible text.
                    visit(Event::Text(""))?;
                }
                Token::EntityDeclaration { .. } => return Err(EpubError::Xml),
                _ => {}
            }
        }
        Ok(())
    }

    pub fn finish(&self) -> Result<()> {
        if !self.stack.is_empty() || !self.root {
            return Err(EpubError::Xml);
        }
        Ok(())
    }
}

fn decode(mut input: &str, mapping: bool) -> Result<Cow<'_, str>> {
    if !input.contains('&') {
        return Ok(Cow::Borrowed(input));
    }
    let mut output = String::with_capacity(input.len());
    while let Some(i) = input.find('&') {
        output.push_str(&input[..i]);
        input = &input[i..];
        let mut stream = Stream::from(input);
        match stream.consume_reference().map_err(|_| EpubError::Xml)? {
            Reference::Char(c) => output.push(c),
            Reference::Entity(name) => output.push_str(match name {
                "nbsp" => "\u{a0}",
                "thinsp" => "\u{2009}",
                "emsp" => "\u{2003}",
                "ensp" => "\u{2002}",
                "mdash" => "—",
                "ndash" => "–",
                "hellip" => "…",
                "shy" if mapping => "\u{ad}",
                "shy" => "",
                "lsquo" => "‘",
                "rsquo" => "’",
                "ldquo" => "“",
                "rdquo" => "”",
                "laquo" => "«",
                "raquo" => "»",
                "bull" => "•",
                "copy" => "©",
                "reg" => "®",
                _ if mapping => return Err(EpubError::Xml),
                _ => &input[..stream.pos()],
            }),
        }
        input = &input[stream.pos()..];
    }
    output.push_str(input);
    Ok(Cow::Owned(output))
}

// The archive still verifies CRC and enforces limits on the original bytes.
// Convert BOM-marked UTF-16 directly into the existing UTF-8 buffer. Between
// calls at most one high surrogate and one byte of the next unit are pending.
#[derive(Default)]
pub(super) enum XmlBytes {
    #[default]
    Start,
    Bom(u8),
    Utf8,
    Utf16 {
        little: bool,
        byte: Option<u8>,
        high: Option<u16>,
    },
}

impl XmlBytes {
    pub(super) fn append(&mut self, mut input: &[u8], done: bool, out: &mut Vec<u8>) -> Result<()> {
        if matches!(self, Self::Start)
            && let Some((&first, rest)) = input.split_first()
        {
            if matches!(first, 0xff | 0xfe) {
                *self = Self::Bom(first);
                input = rest;
            } else {
                *self = Self::Utf8;
            }
        }
        if let Self::Bom(first) = self {
            let Some((&second, rest)) = input.split_first() else {
                return if done {
                    Err(EpubError::Encoding)
                } else {
                    Ok(())
                };
            };
            let little = match (*first, second) {
                (0xff, 0xfe) => true,
                (0xfe, 0xff) => false,
                _ => return Err(EpubError::Encoding),
            };
            *self = Self::Utf16 {
                little,
                byte: None,
                high: None,
            };
            input = rest;
        }
        let Self::Utf16 { little, byte, high } = self else {
            out.try_reserve(input.len()).map_err(|_| EpubError::Limit)?;
            out.extend_from_slice(input);
            return Ok(());
        };

        // At most three UTF-8 bytes per UTF-16 unit, plus a split scalar.
        out.try_reserve(3 * (input.len() / 2) + 4)
            .map_err(|_| EpubError::Limit)?;
        for &next in input {
            let Some(first) = byte.take() else {
                *byte = Some(next);
                continue;
            };
            let unit = if *little {
                u16::from_le_bytes([first, next])
            } else {
                u16::from_be_bytes([first, next])
            };
            let ch = if let Some(lead) = high.take() {
                char::decode_utf16([lead, unit]).next().and_then(|r| r.ok())
            } else if (0xd800..=0xdbff).contains(&unit) {
                *high = Some(unit);
                continue;
            } else {
                char::from_u32(u32::from(unit))
            }
            .ok_or(EpubError::Encoding)?;
            out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
        }
        if done && (byte.is_some() || high.is_some()) {
            return Err(EpubError::Encoding);
        }
        Ok(())
    }
}

// Keep partial UTF-8, references and markup across block boundaries. Long
// character data (including CDATA) can be split without buffering a paragraph.
#[derive(Default)]
pub(super) struct Fragments {
    walker: Walker,
    encoding: XmlBytes,
    pending: Vec<u8>,
    cdata: bool,
    started: bool,
}

impl Fragments {
    pub fn feed(
        &mut self,
        input: &[u8],
        done: bool,
        visit: impl FnMut(Event<'_, '_>) -> Result<()>,
    ) -> Result<()> {
        self.feed_with::<false>(input, done, visit)
    }

    // Normal reading can render unknown entities literally and concatenate
    // CDATA and interrupted text. Those offsets are unsafe for DOM lookup.
    pub(super) fn feed_with<const MAPPING: bool>(
        &mut self,
        input: &[u8],
        done: bool,
        mut visit: impl FnMut(Event<'_, '_>) -> Result<()>,
    ) -> Result<()> {
        self.encoding.append(input, done, &mut self.pending)?;
        let valid = match core::str::from_utf8(&self.pending) {
            Ok(s) => s,
            Err(e) if !done && e.error_len().is_none() => {
                core::str::from_utf8(&self.pending[..e.valid_up_to()])
                    .map_err(|_| EpubError::Encoding)?
            }
            Err(_) => return Err(EpubError::Encoding),
        };
        let mut rest = valid;
        if !self.started && !rest.is_empty() {
            rest = rest.trim_start_matches('\u{feff}');
            self.started = true;
        }
        while !rest.is_empty() {
            if self.cdata {
                let end = rest.find("]]>");
                let n = end.unwrap_or_else(|| before_closing_brackets(rest));
                if n == 0 && end.is_none() {
                    break;
                }
                visit(Event::Text(&rest[..n]))?;
                self.cdata = end.is_none();
                rest = &rest[n + if self.cdata { 0 } else { 3 }..];
                continue;
            }
            if let Some(tail) = rest.strip_prefix("<![CDATA[") {
                if MAPPING || !self.walker.inside() {
                    return Err(EpubError::Xml);
                }
                self.cdata = true;
                rest = tail;
                continue;
            }
            let n = if rest.starts_with('<') {
                let Some(n) = markup_len(rest) else {
                    break;
                };
                n
            } else if let Some(n) = rest.find('<') {
                n
            } else if done {
                rest.len()
            } else {
                // Never hand xmlparser half an entity or half of ']]>'.
                let mut n = rest.len();
                if let Some(i) = rest.rfind('&')
                    && !rest[i..].contains(';')
                {
                    n = i;
                }
                if n == rest.len() {
                    n = before_closing_brackets(rest);
                }
                if n == 0 {
                    break;
                }
                n
            };
            let part = &rest[..n];
            if n > MAX_TOKEN {
                return Err(EpubError::Limit);
            }
            let tokens = if self.walker.inside() {
                Tokenizer::from_fragment(part, 0..part.len())
            } else {
                Tokenizer::from(part)
            };
            self.walker.tokens::<MAPPING>(tokens, &mut visit)?;
            rest = &rest[n..];
        }
        self.pending.drain(..valid.len() - rest.len());
        if self.pending.len() > MAX_TOKEN {
            return Err(EpubError::Limit);
        }
        if done {
            if !self.pending.is_empty() || self.cdata {
                return Err(EpubError::Xml);
            }
            self.walker.finish()?;
        }
        Ok(())
    }
}

const MAX_TOKEN: usize = 8192;

fn before_closing_brackets(s: &str) -> usize {
    s.len() - s.bytes().rev().take(2).take_while(|&b| b == b']').count()
}

fn markup_len(s: &str) -> Option<usize> {
    if s.starts_with("<!--") {
        return s.find("-->").map(|i| i + 3);
    }
    if s.starts_with("<?") {
        return s.find("?>").map(|i| i + 2);
    }
    let mut quote = None;
    for (i, c) in s.bytes().enumerate() {
        if let Some(q) = quote {
            if q == c {
                quote = None;
            }
        } else {
            match c {
                b'"' | b'\'' => quote = Some(c),
                b'>' => return Some(i + 1),
                _ => {}
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epub::xhtml::{self, Flow, Output};

    #[cfg(feature = "references")]
    #[test]
    fn reference_attributes_do_not_change_unqualified_names_or_leak_to_children() {
        walk("<a type='other' epub:type='noteref' id='one' xml:id='two&amp;' foo:id='three'><b/></a>",
            |event| {
                if let Event::Open(tag) = event {
                    if tag.name == "a" {
                        assert_eq!(tag.attr("type"), Some("other"));
                        assert_eq!(tag.attr("id"), Some("one"));
                        assert_eq!(tag.attr("epub:type"), Some("noteref"));
                        assert_eq!(tag.attr("xml:id"), Some("two&"));
                        assert_eq!(tag.attr("foo:id"), None);
                    } else {
                        assert_eq!(tag.attr("epub:type"), None);
                        assert_eq!(tag.attr("xml:id"), None);
                    }
                }
                Ok(())
            }).unwrap();
    }

    #[test]
    fn normalization_is_independent_of_every_split_in_markup_or_utf8() {
        let doc = "\u{feff}<?xml version='1.0'?><!DOCTYPE html><html><head><title>Book</title></head>\
            <body><!--a>b--><h1>A <em>🌱</em> title</h1><p>Cafe\u{301} &amp; &#x2014; a<br/>line</p>\
            <ul><li>item<img alt='a > b'/></li></ul><p hidden=''>invisible</p>\
            <pre>  \r\n<![CDATA[É & <text> ]]]]></pre></body></html>";
        let mut expected = Output::default();
        let label = xhtml::append(doc, &mut expected.text, &mut expected.spans).unwrap();
        for i in 0..=doc.len() {
            let mut xml = Fragments::default();
            let mut out = Output::default();
            let mut flow = Flow::default();
            let (left, right) = doc.as_bytes().split_at(i);
            for (bytes, done) in [(left, false), (right, true)] {
                xml.feed(bytes, done, |event| flow.event(&mut out, event))
                    .unwrap();
            }
            flow.finish().unwrap();
            assert_eq!(flow.label(), label.as_deref(), "split at {i}");
            assert_eq!(out.text, expected.text, "split at {i}");
            assert_eq!(out.spans, expected.spans, "split at {i}");
        }
    }

    #[test]
    fn rich_formatting_spans_are_independent_of_fragment_splits() {
        let doc = "<html><body>\
            <h1 style='text-align:center'>Title <em>one</em></h1>\
            <p align='right'>H<sub>2</sub>O <span style='vertical-align: super'>é</span></p>\
            <ol start='4'><li>Four<ul><li>Nested <strong>bold</strong></li></ul></li><li>Five</li></ol>\
            <hr/>\
            <section><p style='text-indent:1.5em;margin-top:2em'>Été</p>\
            <p/><p>Quiet<br/><br/>Loud</p></section>\
            <blockquote><p>Quoted <i>italic</i></p><p><b>Bold</b> line</p></blockquote>\
            <dl><dt>Term</dt><dd>Def</dd></dl>\
            <figure><img alt='Map'/><figcaption>Caption</figcaption></figure>\
            </body></html>";
        let mut expected = Output::default();
        let label = xhtml::append(doc, &mut expected.text, &mut expected.spans).unwrap();
        for i in 0..=doc.len() {
            let mut xml = Fragments::default();
            let mut out = Output::default();
            let mut flow = Flow::default();
            let (left, right) = doc.as_bytes().split_at(i);
            for (bytes, done) in [(left, false), (right, true)] {
                xml.feed(bytes, done, |event| flow.event(&mut out, event))
                    .unwrap();
            }
            flow.finish().unwrap();
            assert_eq!(flow.label(), label.as_deref(), "split at {i}");
            assert_eq!(out.text, expected.text, "split at {i}");
            assert_eq!(out.spans, expected.spans, "split at {i}");
        }
    }

    #[test]
    fn fragmented_xml_rejects_unbounded_or_incomplete_tokens() {
        let mut fragments = Fragments::default();
        fragments
            .feed(b"<body><img alt='", false, |_| Ok(()))
            .unwrap();
        for _ in 0..7 {
            fragments.feed(&[b'a'; 1024], false, |_| Ok(())).unwrap();
        }
        assert_eq!(
            fragments.feed(&[b'a'; 1024], false, |_| Ok(())),
            Err(EpubError::Limit)
        );
        for doc in [
            "<body>x</html>",
            "<body>&amp",
            "<body><![CDATA[",
            "<body>ok</body><body/>",
            "<!DOCTYPE a [<!ENTITY x 'y'>]><body>&x;</body>",
            "<body><!--",
        ] {
            assert_eq!(
                Fragments::default().feed(doc.as_bytes(), true, |_| Ok(())),
                Err(EpubError::Xml),
                "{doc}"
            );
        }
        assert_eq!(
            Fragments::default().feed(b"<body>\xc3", true, |_| Ok(())),
            Err(EpubError::Encoding)
        );
    }
}
