//! Convert borrowed XML tokens into matched, bounded start/text/end events.
//! Never load an external DTD or expand document-defined entities.
use super::{EpubError, Result};
use alloc::{borrow::Cow, string::String, vec::Vec};
use xmlparser::{ElementEnd, Reference, Stream, Token, Tokenizer};

pub(super) struct Tag<'a, 'b> {
    pub name: &'a str,
    pub parent: &'a str,
    attrs: &'b [(&'a str, Cow<'a, str>)],
}

impl Tag<'_, '_> {
    pub fn attr(&self, name: &str) -> Option<&str> {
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
    let mut stack = Vec::new();
    let mut attrs = Vec::new();
    let mut element = ("", "");
    let mut root = false;
    for token in Tokenizer::from(xml.trim_start_matches('\u{feff}')) {
        match token.map_err(|_| EpubError::Xml)? {
            Token::ElementStart { prefix, local, .. } => {
                element = (prefix.as_str(), local.as_str());
                attrs.clear();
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
                attrs.push((local.as_str(), decode(value.as_str())?));
            }
            Token::ElementEnd {
                end: ElementEnd::Close(prefix, local),
                ..
            } => {
                if stack.pop() != Some((prefix.as_str(), local.as_str())) {
                    return Err(EpubError::Xml);
                }
                visit(Event::Close(local.as_str()))?;
            }
            Token::ElementEnd { end, .. } => {
                if stack.len() >= 128 {
                    return Err(EpubError::Limit);
                }
                if stack.is_empty() {
                    if root {
                        return Err(EpubError::Xml);
                    }
                    root = true;
                }
                let parent = stack.last().map_or("", |&(_, name)| name);
                visit(Event::Open(Tag {
                    name: element.1,
                    parent,
                    attrs: &attrs,
                }))?;
                if end == ElementEnd::Empty {
                    visit(Event::Close(element.1))?;
                } else {
                    stack.push(element);
                }
            }
            Token::Text { text } => visit(Event::Text(&decode(text.as_str())?))?,
            Token::Cdata { text, .. } => visit(Event::Text(text.as_str()))?,
            Token::EntityDeclaration { .. } => return Err(EpubError::Xml),
            _ => {}
        }
    }
    if !stack.is_empty() || !root {
        return Err(EpubError::Xml);
    }
    Ok(())
}

fn decode(mut input: &str) -> Result<Cow<'_, str>> {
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
                _ => &input[..stream.pos()],
            }),
        }
        input = &input[stream.pos()..];
    }
    output.push_str(input);
    Ok(Cow::Owned(output))
}
