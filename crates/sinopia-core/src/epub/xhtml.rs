use super::{
    EpubError, Result,
    xml::{Event, walk},
};
use alloc::{string::String, vec::Vec};
use core::ops::Range;

#[derive(Default)]
pub(super) struct Output {
    pub text: String,
    pub headings: Vec<Range<usize>>,
}

// Delay separators until the next visible character. All state needed across
// fragments lives here, independently of the text already sent to layout.
#[derive(Default)]
pub(super) struct Flow {
    gap: usize,
    space: bool,
    bullet: bool,
    pre: usize,
    last: Option<char>,
    body: bool,
    seen_body: bool,
    hidden: usize,
    heading: bool,
    heading_started: bool,
    heading_count: usize,
    name: String,
    name_complete: bool,
    title: String,
    in_title: bool,
}

impl Flow {
    #[cfg(feature = "sync")]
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
    }

    fn emit(&mut self, out: &mut Output, ch: char) {
        let at = out.text.len();
        out.text.push(ch);
        self.last = Some(ch);
        if self.heading && (self.heading_started || !ch.is_whitespace()) {
            self.heading_started = true;
            if !self.name_complete && self.name.len() < 640 {
                self.name.push(ch);
            }
            if let Some(span) = out.headings.last_mut()
                && span.end == at
            {
                span.end = out.text.len();
            } else {
                out.headings.push(at..out.text.len());
            }
        }
    }

    fn push(&mut self, out: &mut Output, text: &str) {
        for ch in text.chars() {
            if ch == '\u{ad}' {
                continue;
            }
            if self.pre == 0 && ch.is_ascii_whitespace() {
                self.space = true;
                continue;
            }
            if let Some(last) = self.last {
                if self.gap > 0 {
                    for _ in 0..self.gap {
                        self.emit(out, '\n');
                    }
                } else if self.space && !matches!(last, ' ' | '\n') {
                    self.emit(out, ' ');
                }
            }
            self.space = false;
            self.gap = 0;
            if self.bullet {
                self.emit(out, '•');
                self.emit(out, ' ');
                self.bullet = false;
            }
            self.emit(out, ch);
        }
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
                self.body = true;
                self.seen_body = true;
            }
            Event::Close("body") => self.body = false,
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
                let gap = spacing(tag.name);
                if gap > 0 {
                    self.block(gap);
                }
                match tag.name {
                    "br" => {
                        self.gap += 1;
                        if self.gap > 8192 {
                            return Err(EpubError::Limit);
                        }
                    }
                    "img" => self.push(out, tag.attr("alt").unwrap_or("")),
                    "li" => self.bullet = true,
                    "td" | "th" => self.space = true,
                    "pre" => self.pre += 1,
                    h if HEADINGS.contains(&h) => {
                        self.heading = true;
                        self.heading_started = false;
                    }
                    _ => {}
                }
            }
            Event::Text(s) => self.push(out, s),
            Event::Close(tag) => {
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
                if tag == "pre" {
                    self.pre = self.pre.saturating_sub(1);
                }
                if tag == "li" {
                    self.bullet = false;
                }
                let gap = spacing(tag);
                if gap > 0 {
                    self.block(gap);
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
    let mut flow = Flow::default();
    let mut out = Output {
        text: core::mem::take(text),
        headings: core::mem::take(headings),
    };
    walk(xml, |event| flow.event(&mut out, event))?;
    flow.finish()?;
    *text = out.text;
    *headings = out.headings;
    Ok(flow.label().map(String::from))
}
