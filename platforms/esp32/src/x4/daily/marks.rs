//! Local annotations and chapter shortcuts. Keep the book suspended until
//! the original frame or a checked destination has been presented.
use super::{
    Button, Display, Event, Frame, Gesture, Host, Reader, Result, State, View, footer, io,
    review::screen::{Screen, Target},
};
use alloc::{boxed::Box, format, string::String};
use sinopia_core::{Input, ReadingPosition, TextReader, selection::Selection};
use sinopia_device::annotations::{MAX_EXCERPT_BYTES, Mark, Marks};

mod list;
use list::{CLOSE, List};
enum Page {
    Main,
    Select(Selection),
    Detail(usize),
    Remove(usize),
    Progress,
}
pub(super) struct Panel {
    marks: Option<Marks>,
    page: Page,
    focus: usize,
    list: List,
    anchor: ReadingPosition,
    error: Option<&'static str>,
}
enum Action {
    None,
    Redraw,
    Close,
    Changed,
    SaveFailed,
    Jump(ReadingPosition),
    Chapter(usize),
    Contents,
}

fn chapter(pos: ReadingPosition) -> usize {
    pos.chapter.map_or(0, |c| c as usize + 1)
}
fn excerpt(text: &str) -> String {
    let mut s = String::new();
    if s.try_reserve_exact(MAX_EXCERPT_BYTES).is_err() {
        return s;
    }
    for c in text.chars() {
        if s.len() + c.len_utf8() > MAX_EXCERPT_BYTES {
            break;
        }
        if c.is_whitespace() || c.is_control() {
            if !s.is_empty() && !s.ends_with(' ') {
                s.push(' ');
            }
        } else {
            s.push(c);
        }
    }
    s
}
fn mark(reader: &TextReader<'_>, start: ReadingPosition, end: Option<u64>) -> Option<Mark> {
    let pos = reader.position();
    if start.chapter != pos.chapter {
        return None;
    }
    let page = reader.page_text();
    let a = usize::try_from(start.byte_offset.checked_sub(pos.byte_offset)?).ok()?;
    let b = if let Some(end) = end {
        usize::try_from(end.checked_sub(pos.byte_offset)?).ok()?
    } else {
        page.len()
    };
    Some(Mark {
        start,
        end,
        excerpt: excerpt(page.get(a..b)?),
    })
}

impl Panel {
    fn entries(&self) -> &[Mark] {
        self.marks.as_ref().map_or(&[], Marks::entries)
    }
    fn bookmark(&self) -> Option<usize> {
        self.entries()
            .iter()
            .position(|m| m.start == self.anchor && m.end.is_none())
    }
    // Row numbers are identical for hit-testing, focus and painting.
    fn enabled(&self, i: usize, reader: &TextReader<'_>) -> bool {
        match self.page {
            Page::Main => false,
            Page::Detail(_) => matches!(i, 3 | 4),
            Page::Remove(_) => i == 4,
            Page::Progress => match i {
                3 => reader.chapter_index().is_some_and(|n| n > 0),
                4 => true,
                5 => reader
                    .chapter_index()
                    .is_some_and(|n| n + 1 < reader.chapter_count()),
                _ => false,
            },
            Page::Select(_) => false,
        }
    }
    pub(super) fn draw(&self, frame: &mut Frame, reader: &TextReader<'_>) -> Result<()> {
        let title = match &self.page {
            Page::Select(s) => {
                reader.render_highlights(frame, &[s.range()]);
                return Ok(footer::picker(frame, s.anchored())?);
            }
            Page::Main => return self.draw_list(frame, reader),
            Page::Detail(i) => {
                if self.entries()[*i].end.is_some() {
                    "Highlight"
                } else {
                    "Bookmark"
                }
            }
            Page::Remove(_) => "Remove passage?",
            Page::Progress => "Reading progress",
        };
        let mut screen = Screen::new(frame, title)?;
        let entries = self.entries();
        match self.page {
            Page::Detail(i) | Page::Remove(i) => {
                let m = &entries[i];
                screen.center(152, 26, &format!("Chapter {}", chapter(m.start)))?;
                screen.passage(262, &m.excerpt)?;
            }
            Page::Progress => {
                let n = reader.chapter_index().unwrap_or(0);
                let p = reader.progress();
                let percent = if p.book_permille >= 1000 {
                    100
                } else {
                    ((p.book_permille + 5) / 10).min(99)
                };
                screen.center(139, 34, &format!("{percent}% of book"))?;
                let pages = match p.chapter_pages {
                    Some(total) => format!("Page {} of {total}", p.page),
                    None => match reader.estimated_chapter_percent() {
                        Some(pct) => format!("Page {} · ~{pct}% of chapter", p.page),
                        None => format!("Page {}", p.page),
                    },
                };
                screen.center(
                    181,
                    23,
                    &format!("Chapter {} of {}", n + 1, reader.chapter_count()),
                )?;
                screen.center(215, 23, &pages)?;
                let name = reader.chapter_label(n).unwrap_or("");
                if !name.is_empty() {
                    screen.passage(285, &excerpt(name))?;
                }
            }
            _ => {}
        }
        for i in 0..6 {
            if !self.enabled(i, reader) {
                continue;
            }
            let focused = i == self.focus;
            let text = match self.page {
                Page::Main => unreachable!(),
                Page::Progress => match i {
                    3 => "Previous chapter",
                    4 => "Contents",
                    _ => "Next chapter",
                },
                Page::Detail(_) => {
                    if i == 3 {
                        "Go to passage"
                    } else {
                        "Remove…"
                    }
                }
                Page::Remove(_) => "Remove",
                Page::Select(_) => unreachable!(),
            };
            screen.button(Target::Row(i), text, focused)?;
        }
        if let Some(message) = self.error {
            screen.center(653, 23, message)?;
        }
        screen.button(
            Target::Cancel,
            match self.page {
                Page::Main | Page::Progress => "Resume",
                Page::Remove(_) => "Cancel",
                _ => "Back",
            },
            self.focus == 6,
        )
    }
    fn go(&mut self, page: Page, focus: usize) -> Action {
        self.page = page;
        self.error = None;
        self.focus = focus;
        Action::Redraw
    }
    fn fail(&mut self, msg: &'static str) -> Action {
        self.go(Page::Main, CLOSE);
        self.error = Some(msg);
        Action::Redraw
    }
    fn save(&mut self, result: io::Result<()>) -> Action {
        match result {
            Ok(()) => {
                // A failed panel refresh can leave the overlay active. Never
                // reuse an index or repeat a write after committing a removal.
                self.list = List::default();
                self.go(Page::Main, CLOSE);
                Action::Changed
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => self.fail("Already saved"),
            Err(e) => {
                self.fail(if e.kind() == io::ErrorKind::StorageFull {
                    "No space for more passages"
                } else {
                    "Could not save changes"
                });
                Action::SaveFailed
            }
        }
    }
    fn add(&mut self, record: Option<Mark>) -> Action {
        let (Some(marks), Some(m)) = (&mut self.marks, record) else {
            return self.fail("Passage unavailable");
        };
        let result = marks.add(m);
        self.save(result)
    }
    fn back(&mut self) -> Action {
        match self.page {
            Page::Main | Page::Progress => Action::Close,
            Page::Select(_) => self.go(Page::Main, 1),
            Page::Detail(_) => self.go(Page::Main, self.list.last),
            Page::Remove(i) => self.go(Page::Detail(i), 4),
        }
    }
    fn input(&mut self, event: Event, reader: &TextReader<'_>) -> Action {
        use Event::{Button as Key, Touch};
        use Gesture::Tap;
        if matches!(self.page, Page::Main) {
            return self.list_input(event, reader);
        }
        if let Page::Select(s) = &mut self.page {
            match event {
                Key(Button::HoldMiddle) | Touch(Tap(0..86, 748..800)) => return self.back(),
                Key(Button::Page(k)) => {
                    return if s.advance(reader.page_text(), k) {
                        Action::Redraw
                    } else {
                        Action::None
                    };
                }
                Touch(Tap(x, y @ 0..748)) => {
                    return if s.tap(reader, x, y) {
                        Action::Redraw
                    } else {
                        Action::None
                    };
                }
                Key(Button::Middle) | Touch(Tap(90..480, 748..800)) if !s.anchored() => {
                    s.start();
                    return Action::Redraw;
                }
                Touch(Tap(x @ 90..382, 748..800)) if s.anchored() => {
                    let start = x < 238;
                    let direction = match x - if start { 90 } else { 238 } {
                        0..52 => Input::Previous,
                        92..144 => Input::Next,
                        _ => return Action::None,
                    };
                    return if s.adjust(reader.page_text(), start, direction) {
                        Action::Redraw
                    } else {
                        Action::None
                    };
                }
                Key(Button::Middle) | Touch(Tap(386..480, 748..800)) => {
                    let range = s.range();
                    let pos = reader.position();
                    let start = ReadingPosition {
                        byte_offset: pos.byte_offset + range.start as u64,
                        ..pos
                    };
                    return self.add(mark(
                        reader,
                        start,
                        Some(pos.byte_offset + range.end as u64),
                    ));
                }
                _ => return Action::None,
            }
        }
        let row = match event {
            Key(Button::HoldMiddle) => return self.back(),
            Key(Button::Page(k)) => {
                loop {
                    self.focus = (self.focus + if k == Input::Next { 1 } else { 6 }) % 7;
                    if self.focus == 6 || self.enabled(self.focus, reader) {
                        break;
                    }
                }
                return Action::Redraw;
            }
            Key(Button::Middle) => self.focus,
            Touch(Tap(x, y)) if Target::Cancel.contains(x, y) => 6,
            Touch(Tap(x, y)) => (0..6).find(|&i| Target::Row(i).contains(x, y)).unwrap_or(7),
            _ => return Action::None,
        };
        if row == 6 {
            return self.back();
        }
        if !self.enabled(row, reader) {
            return Action::None;
        }
        match self.page {
            Page::Main => unreachable!(),
            Page::Detail(i) if row == 3 => Action::Jump(self.entries()[i].start),
            Page::Detail(i) => self.go(Page::Remove(i), 6),
            Page::Remove(i) => {
                let Some(marks) = &mut self.marks else {
                    return self.fail("Passages unavailable");
                };
                let r = marks.remove(i);
                self.save(r)
            }
            Page::Progress => match row {
                3 => Action::Chapter(reader.chapter_index().unwrap_or(0).saturating_sub(1)),
                5 => Action::Chapter(reader.chapter_index().unwrap_or(0) + 1),
                _ => Action::Contents,
            },
            Page::Select(_) => unreachable!(),
        }
    }
}

impl Reader<'_> {
    pub(super) fn open_marks(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        progress: bool,
    ) -> Result<bool> {
        let view = self.marks_panel(progress)?;
        self.show(panel, host, View::Marks(view))
    }

    pub(super) fn save_selection(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        selection: Selection,
    ) -> Result<bool> {
        let mut view = self.marks_panel(false)?;
        if view.marks.is_none() {
            return self.show(panel, host, View::Marks(view));
        }
        view.page = Page::Select(selection);
        self.stage(panel, host, View::Marks(view))?;
        self.marks_input(panel, host, Event::Button(Button::Middle))
    }

    fn marks_panel(&self, progress: bool) -> Result<Box<Panel>> {
        let session = self.app.session();
        let anchor = session.displayed().ok_or("Missing book")?;
        let marks = if progress {
            None
        } else {
            Marks::load(&self.root.join("Sinopia"), session.reader().book_id()).ok()
        };
        let missing = !progress && marks.is_none();
        let view = Panel {
            marks,
            list: List::default(),
            anchor,
            page: if progress { Page::Progress } else { Page::Main },
            focus: if progress {
                4
            } else if missing {
                CLOSE
            } else {
                0
            },
            error: missing.then_some("Could not read bookmarks"),
        };
        Ok(Box::new(view))
    }

    pub(super) fn marks_input(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        event: Event,
    ) -> Result<bool> {
        let Some(View::Marks(m)) = self.overlay.as_mut().map(|o| &mut o.view) else {
            return Ok(false);
        };
        let action = m.input(event, self.app.session().reader());
        let session = &mut self.app.session;
        let frame = &mut self.app.frame;
        let jump = match action {
            Action::None => return Ok(false),
            Action::Redraw => return self.redraw(panel),
            Action::Close => return self.close(panel, host),
            Action::SaveFailed => {
                self.save_failed(super::Save::Marks);
                return self.redraw(panel);
            }
            Action::Changed => {
                session.update_highlights(frame, m.marks.as_ref().ok_or("No annotations")?)?;
                return self.close(panel, host);
            }
            Action::Contents => {
                let mut toc = super::menu::Contents::default();
                toc.open(session.reader());
                return self.show(panel, host, View::Contents(toc));
            }
            Action::Jump(pos) => session.restore_sync(frame, panel, m.anchor, pos),
            Action::Chapter(index) => session.jump_chapter(frame, panel, index),
        };
        if jump.is_err() {
            return self.show(panel, host, View::ChapterUnavailable);
        }
        self.app.state = State::Awake;
        self.overlay = None;
        Ok(false)
    }
}
