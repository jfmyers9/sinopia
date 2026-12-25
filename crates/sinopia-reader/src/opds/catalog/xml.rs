//! Structural checks that the zero-allocation XML tokenizer leaves to callers.
use super::{Error, Result, String, Vec, alloc::borrow::Cow};
use xmlparser::{ElementEnd, Reference, Stream, Token, Tokenizer, XmlCharExt};

const ATOM: &str = "http://www.w3.org/2005/Atom";
const XML: &str = "http://www.w3.org/XML/1998/namespace";
const DEPTH: usize = 16;
const ATTRIBUTES: usize = 24;
const BINDINGS: usize = 32;

pub(super) fn characters(mut s: &str, mut emit: impl FnMut(char) -> Result<()>) -> Result<()> {
    while let Some((plain, _)) = s.split_once('&') {
        plain.chars().try_for_each(&mut emit)?;
        s = &s[plain.len()..];
        let mut stream = Stream::from(s);
        let Ok(Reference::Char(ch)) = stream.consume_reference() else {
            return Err(Error::Xml);
        };
        // xmlparser substitutes U+FFFD for out-of-range character references.
        if ch == '\u{fffd}' {
            return Err(Error::Xml);
        }
        emit(ch)?;
        s = &s[stream.pos()..];
    }
    s.chars().try_for_each(emit)
}

type Name<'a> = (&'a str, &'a str);
type Binding<'a> = (&'a str, &'a str);

#[derive(Default)]
pub(super) struct Attributes<'a>(Vec<(Name<'a>, &'a str)>);

impl Attributes<'_> {
    pub(super) fn get(&self, key: &str, limit: usize) -> Result<Cow<'_, str>> {
        let mut value = String::new();
        if let Some((_, raw)) = self.0.iter().find(|(name, _)| *name == ("", key)) {
            if !raw.contains('&') {
                if raw.len() > limit {
                    return Err(Error::Limit);
                }
                return Ok(Cow::Borrowed(raw));
            }
            value
                .try_reserve_exact(raw.len().min(limit))
                .map_err(|_| Error::Limit)?;
            characters(raw, |ch| {
                if value.len() + ch.len_utf8() > limit {
                    return Err(Error::Limit);
                }
                value.push(ch);
                Ok(())
            })?;
        }
        Ok(Cow::Owned(value))
    }
}

// Empty names denote foreign elements. Depth counts the feed as level 1.
pub(super) enum Event<'a> {
    Start(usize, &'a str, &'a Attributes<'a>),
    Text(&'a str, bool),
    End(usize, &'a str),
}

fn namespace<'a>(bindings: &[Binding<'a>], prefix: &str) -> Result<&'a str> {
    if prefix == "xml" {
        return Ok(XML);
    }
    match bindings.iter().rev().find(|(p, _)| *p == prefix) {
        Some((_, uri)) => Ok(uri),
        None if prefix.is_empty() => Ok(""),
        None => Err(Error::Xml),
    }
}

pub(super) fn walk(xml: &str, mut visit: impl FnMut(Event<'_>) -> Result<()>) -> Result<()> {
    let mut stack = Vec::new();
    let mut bindings = Vec::new();
    let mut attrs = Attributes::default();
    let mut pending = None;
    let mut root = false;
    if !xml.chars().all(|c| c.is_xml_char()) {
        return Err(Error::Xml);
    }
    for token in Tokenizer::from(xml) {
        match token.map_err(|_| Error::Xml)? {
            Token::Declaration {
                version, encoding, ..
            } if version.as_str() == "1.0"
                && encoding.is_none_or(|v| v.as_str().eq_ignore_ascii_case("utf-8")) => {}
            Token::Comment { .. } => {}
            Token::ElementStart { prefix, local, .. } => {
                pending = Some(((prefix.as_str(), local.as_str()), bindings.len()));
                attrs.0.clear();
            }
            Token::Attribute {
                prefix,
                local,
                value,
                ..
            } => {
                let name = (prefix.as_str(), local.as_str());
                let value = value.as_str();
                if attrs.0.len() == ATTRIBUTES {
                    return Err(Error::Limit);
                }
                if name == ("xml", "base") || attrs.0.iter().any(|(n, _)| *n == name) {
                    return Err(Error::Xml);
                }
                characters(value, |_| Ok(()))?;
                let binding = match name {
                    ("", "xmlns") => Some(""),
                    ("xmlns", p) => Some(p),
                    _ => None,
                };
                if let Some(p) = binding {
                    if bindings.len() == BINDINGS {
                        return Err(Error::Limit);
                    }
                    if p == "xmlns"
                        || (p == "xml") != (value == XML)
                        || (!p.is_empty() && value.is_empty())
                        || value.contains('&')
                        || value == "http://www.w3.org/2000/xmlns/"
                    {
                        return Err(Error::Xml);
                    }
                    bindings.try_reserve(1).map_err(|_| Error::Limit)?;
                    bindings.push((p, value));
                }
                attrs.0.try_reserve(1).map_err(|_| Error::Limit)?;
                attrs.0.push((name, value));
            }
            Token::ElementEnd { end, .. } => {
                if let ElementEnd::Close(prefix, local) = end {
                    let Some((name, tag, before)) = stack.pop() else {
                        return Err(Error::Xml);
                    };
                    if name != (prefix.as_str(), local.as_str()) {
                        return Err(Error::Xml);
                    }
                    visit(Event::End(stack.len() + 1, tag))?;
                    bindings.truncate(before);
                    continue;
                }
                if stack.len() == DEPTH {
                    return Err(Error::Limit);
                }
                let (name, before) = pending.take().ok_or(Error::Xml)?;
                // Resolve only after reading the whole start tag. Different
                // prefixes can still name the same attribute.
                for (index, &((prefix, local), _)) in attrs.0.iter().enumerate() {
                    if matches!(prefix, "" | "xmlns") {
                        continue;
                    }
                    let uri = namespace(&bindings, prefix)?;
                    for &((other, key), _) in &attrs.0[..index] {
                        if local == key
                            && !matches!(other, "" | "xmlns")
                            && namespace(&bindings, other)? == uri
                        {
                            return Err(Error::Xml);
                        }
                    }
                }
                let tag = if namespace(&bindings, name.0)? == ATOM {
                    name.1
                } else {
                    ""
                };
                if stack.is_empty() {
                    if root || tag != "feed" {
                        return Err(Error::Xml);
                    }
                    root = true;
                }
                visit(Event::Start(stack.len() + 1, tag, &attrs))?;
                if end == ElementEnd::Empty {
                    visit(Event::End(stack.len() + 1, tag))?;
                    bindings.truncate(before);
                } else {
                    stack.try_reserve(1).map_err(|_| Error::Limit)?;
                    stack.push((name, tag, before));
                }
            }
            Token::Text { text } => visit(Event::Text(text.as_str(), false))?,
            Token::Cdata { text, .. } => visit(Event::Text(text.as_str(), true))?,
            // No DTD, entity declarations or processing instructions.
            _ => return Err(Error::Xml),
        }
    }
    if !root || pending.is_some() || !stack.is_empty() {
        return Err(Error::Xml);
    }
    Ok(())
}
