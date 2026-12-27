//! A cancellable, read-only lookup until the requested location is known.
//! Only the final navigation uses the live screen and session.
use super::{DesktopStore, EventSink, ReadingView};
use sinopia_core::{
    Frame, Jump, ReadingPosition,
    controls::{Change, Command, labels::draw},
    touch::Gesture,
};
use sinopia_fonts::{SANS, SERIF};
use std::{
    fmt::Display,
    time::{Duration, Instant},
};
use winit::keyboard::{Key, NamedKey};

pub(crate) const TITLE: &str = "Go to Page or Percentage";
pub(crate) const BUSY: &str = "Finding location…";
const HELP: &str = "Try 12, 5:3 for chapter 5 page 3, or 72%.";
const CHAPTER: &str = "Choose a valid EPUB chapter and page.";
const NO_CHAPTER_PAGE: &str = "Page outside this chapter.";
const RANGE: &str = "Use a percentage from 0% to 100%.";
const PAGE: &str = "Page numbers start at 1.";
const NO_PAGE: &str = "Page outside this book. Try a smaller number.";

#[derive(Default)]
pub(super) struct Panel {
    pub(super) input: String,
    scan: Option<Jump>,
    error: Option<&'static str>,
}

fn parse(value: &str, current: Option<usize>) -> Result<Jump, &'static str> {
    let positive = |s: &str| {
        let s = s.trim();
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(CHAPTER);
        }
        s.parse::<usize>().ok().filter(|&n| n > 0).ok_or(CHAPTER)
    };
    if let Some((chapter, page)) = value.split_once(':') {
        current.ok_or(CHAPTER)?;
        return Ok(Jump::chapter_page(positive(chapter)? - 1, positive(page)?));
    }
    if let Some(page) = value.strip_prefix(['c', 'C']) {
        return Ok(Jump::chapter_page(current.ok_or(CHAPTER)?, positive(page)?));
    }
    let (text, percent) = value
        .strip_suffix('%')
        .map_or((value, false), |s| (s.trim_end(), true));
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(HELP);
    }
    if percent {
        let p = text.parse::<u8>().map_err(|_| RANGE)?;
        if p > 100 {
            return Err(RANGE);
        }
        Ok(Jump::percent(p))
    } else {
        let n = text.parse::<usize>().map_err(|_| NO_PAGE)?;
        if n == 0 {
            return Err(PAGE);
        }
        Ok(Jump::page(n))
    }
}

impl Panel {
    pub fn busy(&self) -> bool {
        self.scan.is_some()
    }
    pub fn status(&self) -> &'static str {
        if self.busy() {
            BUSY
        } else {
            self.error.unwrap_or(HELP)
        }
    }
    pub fn resized(&mut self) {
        if self.busy() && !self.input.trim().ends_with('%') {
            self.scan = None;
            self.error = Some("Page layout changed. Confirm the page again.");
        }
    }
    pub fn insert(&mut self, text: &str) {
        if self.busy() {
            return;
        }
        if text.len() > 20 - self.input.len()
            || !text
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'%' | b' ' | b':' | b'c' | b'C'))
        {
            // Never navigate on a truncated or partially accepted paste.
            self.input.clear();
            self.error = Some(HELP);
            return;
        }
        self.error = None;
        self.input.push_str(text);
    }
    fn submit(&mut self, chapter: Option<usize>) {
        if !self.busy() {
            match parse(self.input.trim(), chapter) {
                Ok(scan) => {
                    self.error = None;
                    self.scan = Some(scan);
                }
                Err(e) => self.error = Some(e),
            }
        }
    }
    // Fixed panel profiles and non-AppKit hosts use the shared labels.
    pub fn draw(&self, frame: &mut Frame, scale: u16) {
        frame.clear();
        let u = (usize::from(scale) * 16 / 100)
            .min(frame.width() / 23)
            .min(frame.height() / 16)
            .max(1);
        let edge = frame.width().saturating_sub(u);
        draw(frame, SERIF, "Go to", u, u, u * 2, edge);
        draw(
            frame,
            SANS,
            "Book page, chapter:page or %",
            u,
            4 * u,
            u,
            edge,
        );
        for y in 6 * u..(9 * u).min(frame.height()) {
            for x in u..edge {
                frame.set_gray(x, y, 232);
            }
        }
        let value = if self.input.is_empty() {
            "12, 5:3 or 72%"
        } else {
            &self.input
        };
        draw(frame, SANS, value, 2 * u, 7 * u, 3 * u / 2, edge);
        let mut text = self.status();
        for row in 0..2 {
            let n = draw(frame, SANS, text, u, (10 + row * 2) * u, u, edge);
            text = text[n..].trim_start();
            if text.is_empty() {
                break;
            }
        }
        let bottom = frame.height().saturating_sub(2 * u);
        draw(frame, SANS, "Esc · Cancel", u, bottom, u, edge);
        if !self.busy() {
            draw(
                frame,
                SANS,
                "Enter · Go",
                frame.width() / 2,
                bottom,
                u,
                edge,
            );
        }
    }
}

impl<S: DesktopStore<Error: Display>, F: EventSink> ReadingView<'_, S, F> {
    pub(super) fn destination_key(&mut self, key: &Key) -> Change {
        let Some(panel) = &mut self.destination else {
            return Change::None;
        };
        match key {
            Key::Named(NamedKey::Escape) => return self.destination_command(Command::Back),
            Key::Named(NamedKey::Enter) => return self.destination_command(Command::Select),
            _ if panel.busy() => return Change::None,
            Key::Named(NamedKey::Backspace | NamedKey::Delete) => {
                panel.input.pop();
                panel.error = None;
            }
            Key::Named(NamedKey::Clear) => {
                panel.input.clear();
                panel.error = None;
            }
            Key::Character(text) => panel.insert(text),
            _ => return Change::None,
        }
        Change::Redraw
    }
    pub(super) fn destination_touch(&mut self, gesture: Gesture, frame: &Frame) -> Change {
        if let Gesture::Tap(x, y) = gesture
            && usize::from(y) >= frame.height().saturating_mul(4) / 5
        {
            self.destination_command(if usize::from(x) < frame.width() / 2 {
                Command::Back
            } else {
                Command::Select
            })
        } else {
            Change::None
        }
    }
    pub(super) fn destination_command(&mut self, cmd: Command) -> Change {
        match cmd {
            Command::Back => {
                self.destination = None;
                self.overlay_changed(Change::Closed)
            }
            Command::Select => {
                if let Some(panel) = &mut self.destination {
                    panel.submit(self.screen.reader().chapter_index());
                }
                Change::Redraw
            }
            _ => Change::None,
        }
    }
    pub(super) fn advance_destination(&mut self) -> bool {
        if !self.session.accepts_input()
            || self.session.occluded()
            || self.recovery.prompt.is_some()
        {
            return false;
        }
        let Some(panel) = &mut self.destination else {
            return false;
        };
        let Some(scan) = &mut panel.scan else {
            return false;
        };
        let start = Instant::now();
        // A layout page or decoder block can overrun the time slice.
        for _ in 0..32 {
            match scan.advance(self.screen.reader()) {
                Ok(false) if start.elapsed() < Duration::from_millis(6) => continue,
                Ok(false) => break,
                Ok(true) => {
                    if let Some(position) = scan.position() {
                        // A saved word or search hit can be inside the requested
                        // page. Re-entering its number must preserve that anchor.
                        let same_page = !panel.input.trim().ends_with('%')
                            && self.screen.reader().position() == position;
                        self.finish_destination(if same_page {
                            self.screen.anchor()
                        } else {
                            position
                        });
                    } else {
                        let text = panel.input.trim();
                        panel.error = Some(if text.contains(':') || text.starts_with(['c', 'C']) {
                            NO_CHAPTER_PAGE
                        } else {
                            NO_PAGE
                        });
                        panel.scan = None;
                    }
                    break;
                }
                Err(_) => {
                    panel.error = Some("Could not read this location.");
                    panel.scan = None;
                    break;
                }
            }
        }
        true
    }
    fn finish_destination(&mut self, position: ReadingPosition) {
        if self.screen.anchor() != position {
            self.go_to_passage(position, None);
            if self.screen.anchor() != position {
                if let Some(panel) = &mut self.destination {
                    panel.scan = None;
                    panel.error = Some("Location unavailable. Try another destination.");
                }
                return;
            }
            self.tools.show_destination(&mut self.screen);
        }
        self.destination = None;
        self.overlay_changed(Change::Closed);
    }
}
