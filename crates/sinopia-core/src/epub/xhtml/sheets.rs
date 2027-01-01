//! Small, local subset of CSS for reflow. A publication compiles manifest
//! resources once during bounded metadata discovery. Each chapter selects
//! its linked rules and its own head styles in document order. No style
//! changes normalized text or performs I/O in a decoder step.
use super::{
    StyleFlags,
    styles::{Cascade, Declarations},
};
use crate::{
    BookId, ReadAt,
    epub::{
        EpubLimits, Files,
        limits::Budget,
        media_type, resolve,
        xml::{Event, Tag},
    },
};
use alloc::{rc::Rc, string::String, vec::Vec};
use core::fmt;

const MAX_FILES: usize = 16;
const MAX_SELECTOR: usize = 96;

#[derive(Default, Debug)]
pub(in crate::epub) struct Manifest {
    paths: Vec<String>,
    bytes: usize,
}

impl Manifest {
    pub fn offer(&mut self, package: &str, href: &str, limits: EpubLimits) {
        if self.paths.len() >= MAX_FILES || self.bytes >= limits.metadata_string_bytes.min(8192) {
            return;
        }
        if let Ok(path) = resolve(package, href)
            && self.bytes + path.len() <= limits.metadata_string_bytes.min(8192)
            && !self.paths.contains(&path)
            && self.paths.try_reserve(1).is_ok()
        {
            self.bytes += path.len();
            self.paths.push(path);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    // Reserve optional paths only after the required package and cover.
    pub fn fit(&mut self, strings: &mut Budget) {
        self.paths.retain(|path| strings.charge(path.len()).is_ok());
    }

    pub fn encrypted(&mut self, path: &str) {
        self.paths.retain(|s| s != path);
    }
}

type Rules = Rc<Vec<Rule>>;

#[derive(Default)]
pub(in crate::epub) struct Catalogue {
    sheets: Vec<(String, Rules)>,
    pub paths: Vec<String>,
    max_bytes: usize,
    max_rules: usize,
}

impl Catalogue {
    pub fn load<R: ReadAt<Error: fmt::Display>>(
        files: &mut Files<'_, R>,
        manifest: Manifest,
        spine: &[String],
        reserve: usize,
    ) -> Self {
        let limits = files.limits;
        let small = limits.metadata_bytes <= EpubLimits::embedded().metadata_bytes;
        let max_rules = if small { 64 } else { 256 };
        let max_bytes = limits.metadata_bytes.min(if small { 8192 } else { 65536 });
        let mut result = Self {
            max_bytes,
            max_rules,
            ..Default::default()
        };
        let mut bytes = max_bytes.min(files.remaining().saturating_sub(reserve));
        let mut rules = max_rules;
        for path in manifest.paths {
            if rules == 0 || bytes == 0 {
                break;
            }
            if spine.contains(&path) {
                continue;
            }
            // Count attempted reads too. A broken or oversized stylesheet
            // can never consume the remaining mandatory chapter allowance.
            let Some(size) = files.resource(&path).ok().and_then(|r| r.sizes(bytes).ok()) else {
                continue;
            };
            bytes -= size.0;
            if let Ok(source) = files.read(&path, size.0)
                && source.len() <= max_bytes
                && let Some(parsed) = parse(&source, rules)
                && result.sheets.try_reserve(1).is_ok()
            {
                rules -= parsed.len();
                result.sheets.push((path, parsed));
            }
        }
        result
    }

    pub fn bind(&mut self, paths: Vec<String>) {
        if !self.sheets.is_empty() {
            self.paths = paths;
        }
    }

    // CSS revisions change the disposable spans and page index even when
    // the XHTML and the user's durable progress identity remain unchanged.
    pub fn cache_id(&self, mut id: BookId) -> BookId {
        id.feed(b"publisher-styles-v2");
        id.feed(&(self.max_rules as u32).to_le_bytes());
        id.feed(&(self.max_bytes as u32).to_le_bytes());
        id.feed(&[self.sheets.len() as u8]);
        for (path, rules) in &self.sheets {
            id.feed(&(rules.len() as u32).to_le_bytes());
            id.feed(path.as_bytes());
            id.feed(&[0]);
            for rule in rules.iter() {
                id.feed(rule.selector.as_bytes());
                id.feed(&[0]);
                id.feed(&rule.properties.bytes());
            }
        }
        for path in &self.paths {
            id.feed(path.as_bytes());
            id.feed(&[0]);
        }
        id
    }
}

#[derive(Default)]
pub(super) struct Sheet {
    groups: Vec<Rules>,
    pending: Option<String>,
    rules: usize,
    bytes: usize,
    sources: usize,
}

fn supported(tag: &Tag<'_, '_>) -> bool {
    tag.attr("disabled").is_none()
        && tag
            .attr("type")
            .is_none_or(|t| media_type(t).eq_ignore_ascii_case("text/css"))
        && tag.attr("media").is_none_or(|s| {
            s.is_empty()
                || s.split(',').any(|m| {
                    let m = m.trim();
                    m.eq_ignore_ascii_case("all") || m.eq_ignore_ascii_case("screen")
                })
        })
}

impl Sheet {
    fn add(&mut self, rules: Rules, limit: usize) {
        if self.rules + rules.len() <= limit && self.groups.try_reserve(1).is_ok() {
            self.rules += rules.len();
            self.groups.push(rules);
        }
    }

    pub fn head(&mut self, event: &Event<'_, '_>, book: &Catalogue, path: &str) {
        match event {
            Event::Open(tag)
                if tag.parent == "head" && self.sources < MAX_FILES && supported(tag) =>
            {
                match tag.name {
                    "style" => {
                        self.sources += 1;
                        self.pending = Some(String::new());
                    }
                    "link"
                        if tag
                            .attr("rel")
                            .is_some_and(|rel| rel.trim().eq_ignore_ascii_case("stylesheet")) =>
                    {
                        self.sources += 1;
                        if !book.sheets.is_empty()
                            && let Some(link) =
                                tag.attr("href").and_then(|h| resolve(path, h.trim()).ok())
                            && let Some((_, rules)) = book.sheets.iter().find(|(p, _)| *p == link)
                        {
                            self.add(rules.clone(), book.max_rules);
                        }
                    }
                    _ => (),
                }
            }
            Event::Open(_) => self.pending = None,
            Event::Text(s) => {
                if let Some(source) = &mut self.pending {
                    self.bytes += s.len();
                    if self.bytes <= book.max_bytes && source.try_reserve(s.len()).is_ok() {
                        source.push_str(s);
                    } else {
                        self.pending = None;
                    }
                }
            }
            Event::Close("style") => {
                if let Some(source) = self.pending.take()
                    && let Some(rules) = parse(&source, book.max_rules - self.rules)
                {
                    self.add(rules, book.max_rules);
                }
            }
            _ => (),
        }
    }

    pub fn apply(
        &self,
        tag: &Tag<'_, '_>,
        block: bool,
        flags: &mut StyleFlags,
        cascade: &mut Cascade,
    ) {
        if self.groups.is_empty() {
            return;
        }
        let classes = tag.attr("class").filter(|v| v.len() <= 512).unwrap_or("");
        let id = tag.attr("id");
        for group in &self.groups {
            for rule in group.iter() {
                if rule.matches(tag.name, classes, id) {
                    rule.properties
                        .apply(rule.specificity, block, flags, cascade);
                }
            }
        }
    }
}

/// Selectors are one compound: a type or wildcard plus up to four classes
/// and one id. Unsupported combinators, pseudo-classes and attributes never
/// collapse to a broader match. Selector lists compile into separate rules.
struct Rule {
    selector: String,
    specificity: u8,
    properties: Declarations,
}

fn segments(selector: &str) -> impl Iterator<Item = &str> {
    let mut remaining = selector;
    core::iter::from_fn(move || {
        let first = remaining.chars().next()?;
        let len = remaining[first.len_utf8()..]
            .find(['#', '.'])
            .map_or(remaining.len(), |i| i + first.len_utf8());
        let (head, tail) = remaining.split_at(len);
        remaining = tail;
        Some(head)
    })
}

impl Rule {
    fn new(s: &str, properties: Declarations) -> Option<Self> {
        if s.is_empty() || s.len() > MAX_SELECTOR {
            return None;
        }
        let mut specificity = 0;
        let mut classes = 0;
        let mut id = false;
        for part in segments(s) {
            let name = if let Some(c) = part.strip_prefix('.') {
                classes += 1;
                if classes > 4 {
                    return None;
                }
                specificity += 2;
                c
            } else if let Some(value) = part.strip_prefix('#') {
                if id {
                    return None;
                }
                id = true;
                specificity += 16;
                value
            } else if part == "*" {
                continue;
            } else {
                specificity += 1;
                part
            };
            if name.is_empty()
                || !name
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_'))
            {
                return None;
            }
        }
        Some(Self {
            selector: Budget(MAX_SELECTOR).copy(s).ok()?,
            specificity,
            properties,
        })
    }

    fn matches(&self, tag: &str, classes: &str, id: Option<&str>) -> bool {
        if (id.is_none() && self.specificity >= 16)
            || (classes.is_empty() && self.specificity & 14 != 0)
        {
            return false;
        }
        segments(&self.selector).all(|part| {
            if let Some(class) = part.strip_prefix('.') {
                classes.split_ascii_whitespace().any(|c| c == class)
            } else if let Some(value) = part.strip_prefix('#') {
                id == Some(value)
            } else {
                part == "*" || part == tag
            }
        })
    }
}

fn parse(css: &str, limit: usize) -> Option<Rules> {
    if limit == 0 {
        return None;
    }
    // Remove comments and mask quoted values and functions so delimiters
    // inside them cannot introduce declarations or rules. Skip nested blocks
    // (e.g. @media) as a unit. No @import or URL is ever fetched.
    let mut clean = String::new();
    clean.try_reserve_exact(css.len()).ok()?;
    let mut chars = css.trim_start_matches('\u{feff}').chars().peekable();
    let mut parens = 0usize;
    while let Some(c) = chars.next() {
        match c {
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '*' && chars.peek() == Some(&'/') {
                        chars.next();
                        break;
                    }
                }
                clean.push(' ');
            }
            '\'' | '"' => {
                clean.push('?');
                while let Some(ch) = chars.next() {
                    if ch == '\\' {
                        chars.next();
                    } else if ch == c {
                        break;
                    }
                }
            }
            '\\' => {
                chars.next();
                clean.push('?');
            }
            '(' => {
                parens += 1;
                clean.push('?');
            }
            ')' if parens > 0 => parens -= 1,
            _ if parens == 0 => clean.push(c),
            _ => (),
        }
    }

    let mut rules = Vec::new();
    let mut start = 0;
    let mut selectors = None;
    let mut depth = 0usize;
    for (i, c) in clean.char_indices() {
        match c {
            ';' if depth == 0 => start = i + 1,
            '{' => {
                selectors = (depth == 0).then(|| clean[start..i].trim());
                depth += 1;
                start = i + 1;
            }
            '}' if depth == 1 => {
                depth = 0;
                if let Some(list) = selectors.take().filter(|s| !s.starts_with('@')) {
                    let properties = Declarations::parse(&clean[start..i]);
                    if !properties.is_empty() {
                        for s in list.split(',') {
                            if let Some(rule) = Rule::new(s.trim(), properties) {
                                rules.try_reserve(1).ok()?;
                                rules.push(rule);
                                if rules.len() == limit {
                                    return Some(Rc::new(rules));
                                }
                            }
                        }
                    }
                }
                start = i + 1;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                start = i + 1;
            }
            _ => (),
        }
    }
    (!rules.is_empty()).then(|| Rc::new(rules))
}

#[cfg(test)]
mod tests;
