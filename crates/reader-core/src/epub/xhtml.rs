use super::{
    EpubError, Result,
    xml::{Event, walk},
};
use alloc::{string::String, vec::Vec};
use core::ops::Range;

// Delay separators until the next visible character. Inline tags can split
// a word; nested blocks and source indentation must not add blank lines.
struct Flow<'a> {
    text: &'a mut String,
    start: usize,
    gap: usize,
    space: bool,
    bullet: bool,
    pre: usize,
}

impl Flow<'_> {
    fn block(&mut self, lines: usize) {
        self.gap = self.gap.max(lines);
        self.space = false;
    }

    fn push(&mut self, text: &str) {
        for ch in text.chars() {
            if ch == '\u{ad}' {
                continue;
            }
            if self.pre == 0 && ch.is_ascii_whitespace() {
                self.space = true;
                continue;
            }
            if self.text.len() > self.start {
                if self.gap > 0 {
                    self.text.extend(core::iter::repeat_n('\n', self.gap));
                } else if self.space && !self.text.ends_with([' ', '\n']) {
                    self.text.push(' ');
                }
            }
            self.space = false;
            self.gap = 0;
            if self.bullet {
                self.text.push_str("• ");
                self.bullet = false;
            }
            self.text.push(ch);
        }
    }
}

const HEADINGS: [&str; 6] = ["h1", "h2", "h3", "h4", "h5", "h6"];

fn spacing(tag: &str) -> usize {
    match tag {
        "p" | "blockquote" | "pre" | "figure" | "hr" | "ul" | "ol" => 2,
        "div" | "section" | "article" | "li" | "dt" | "dd" | "tr" | "figcaption" | "address" => 1,
        _ if HEADINGS.contains(&tag) => 2,
        _ => 0,
    }
}

pub(super) fn append(
    xml: &str,
    text: &mut String,
    headings: &mut Vec<Range<usize>>,
) -> Result<Option<String>> {
    let start = text.len();
    let mut flow = Flow {
        text,
        start,
        gap: 0,
        space: false,
        bullet: false,
        pre: 0,
    };
    let mut body = false;
    let mut seen_body = false;
    let mut hidden = 0;
    let mut heading = None;
    let mut name = None;
    let mut title = String::new();
    let mut in_title = false;
    walk(xml, |event| {
        match event {
            Event::Open(_) if hidden > 0 => hidden += 1,
            Event::Close(_) if hidden > 0 => hidden -= 1,
            Event::Text(_) if hidden > 0 => {}
            Event::Open(tag) if tag.name == "body" => {
                if seen_body {
                    return Err(EpubError::Xml);
                }
                body = true;
                seen_body = true;
            }
            Event::Close("body") => body = false,
            Event::Open(tag) if !body => in_title = tag.parent == "head" && tag.name == "title",
            Event::Close("title") if !body => in_title = false,
            Event::Text(s) if !body && in_title => title.push_str(s),
            _ if !body => {}
            Event::Open(tag) => {
                if matches!(
                    tag.name,
                    "script" | "style" | "svg" | "template" | "noscript" | "rt" | "rp"
                ) || tag.attr("hidden").is_some()
                    || tag.attr("aria-hidden") == Some("true")
                {
                    hidden = 1;
                    return Ok(());
                }
                let gap = spacing(tag.name);
                if gap > 0 {
                    flow.block(gap);
                }
                match tag.name {
                    "br" => flow.gap += 1,
                    "img" => flow.push(tag.attr("alt").unwrap_or("")),
                    "li" => flow.bullet = true,
                    "td" | "th" => flow.space = true,
                    "pre" => flow.pre += 1,
                    h if HEADINGS.contains(&h) => heading = Some(flow.text.len()),
                    _ => {}
                }
            }
            Event::Text(s) => flow.push(s),
            Event::Close(tag) => {
                if HEADINGS.contains(&tag)
                    && let Some(at) = heading.take()
                {
                    let label = flow.text[at..].trim_start();
                    if !label.is_empty() {
                        if headings.len() >= 65536 {
                            return Err(EpubError::Limit);
                        }
                        headings.push(flow.text.len() - label.len()..flow.text.len());
                        if name.is_none() {
                            name = Some(label.chars().take(160).collect());
                        }
                    }
                }
                if tag == "pre" {
                    flow.pre = flow.pre.saturating_sub(1);
                }
                if tag == "li" {
                    flow.bullet = false;
                }
                let gap = spacing(tag);
                if gap > 0 {
                    flow.block(gap);
                }
            }
        }
        Ok(())
    })?;
    if !seen_body {
        return Err(EpubError::Xml);
    }
    Ok(name
        .or_else(|| (!title.trim().is_empty()).then(|| title.trim().chars().take(160).collect())))
}
