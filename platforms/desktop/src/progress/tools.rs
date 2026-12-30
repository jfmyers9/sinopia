//! Per-open navigation and transient reader controls. Only committing an
//! annotation writes its store. Explicit jumps use the normal session effects.
#[cfg(target_os = "macos")]
mod accessibility;
mod find;
mod list;
mod note;
mod passages;
mod tint;

use super::{EventSink, ReadingView, marks::Annotations};
use crate::window::{ReaderAction as Action, ReaderTools, WindowView};
use find::Find;
use sinopia_core::{
    Frame, Input, ReadingPosition, SearchHit,
    controls::{Change, Command, ReaderScreen},
    touch::{Direction, Gesture},
};
use sinopia_device::annotations::Filter;
use sinopia_reader::history::History;
use std::{cell::RefCell, fmt::Display, path::Path};
use winit::keyboard::{Key, NamedKey};

thread_local! {
    // X11 needs the owner alive for as long as the clipboard is offered.
    static CLIPBOARD: RefCell<Option<arboard::Clipboard>> = const { RefCell::new(None) };
}

fn copy(text: &str) -> Result<(), &'static str> {
    CLIPBOARD.with_borrow_mut(|slot| {
        if slot.is_none() {
            *slot = arboard::Clipboard::new().ok();
        }
        slot.as_mut()
            .ok_or("Clipboard unavailable")?
            .set_text(text)
            .map_err(|_| "Could not copy selection")
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Find,
    Marks,
    Remove,
}

pub(super) struct Tools {
    pub(super) marks: Annotations,
    note: Option<note::Draft>,
    #[cfg(target_os = "macos")]
    export_requested: bool,
    panel: Option<Panel>,
    find: Find,
    // Ordinal within the current filter. Resolve to a store index only at an action.
    mark_index: usize,
    filter: Filter,
    layout: std::cell::Cell<Option<passages::Layout>>,
    hit: Option<(ReadingPosition, u64)>,
    history: History,
    pub(super) message: Option<&'static str>,
}

impl Tools {
    pub fn new(root: Option<&Path>, screen: &ReaderScreen<'_>) -> Self {
        Self {
            note: None,
            #[cfg(target_os = "macos")]
            export_requested: false,
            marks: Annotations::new(root, screen.reader().book_id()),
            panel: None,
            find: Find::default(),
            mark_index: 0,
            filter: Filter::All,
            layout: Default::default(),
            hit: None,
            history: History::default(),
            message: None,
        }
    }

    pub fn open(&self) -> bool {
        self.panel.is_some() || self.note.is_some()
    }
    pub fn editing(&self) -> bool {
        self.panel == Some(Panel::Find) || self.note.is_some()
    }

    pub fn status(&self, screen: &ReaderScreen<'_>) -> ReaderTools {
        let selection = !self.open() && self.marks.selected(screen.reader()).is_some();
        let bookmarked = self.marks.anchored(screen.anchor());
        ReaderTools {
            illustration: false,
            unsaved: false,
            selection,
            bookmarked,
            previous: self.history.target(Input::Previous).is_some(),
            next: self.history.target(Input::Next).is_some(),
            matches: !self.find.hits().is_empty(),
            title: if self.note_open() {
                Some("Edit Note")
            } else {
                match self.panel {
                    Some(Panel::Find) => Some("Find in Book"),
                    Some(Panel::Marks) => Some("Bookmarks & Highlights"),
                    Some(Panel::Remove) => Some("Remove Saved Passage"),
                    None => None,
                }
            },
            notice: self.message.or(if selection {
                Some("D   Look up   ·   N   Add note   ·   Esc to clear")
            } else if bookmarked {
                Some("Bookmarked")
            } else {
                None
            }),
        }
    }

    pub fn refresh(&self, screen: &mut ReaderScreen<'_>) {
        let mut ranges = self.marks.ranges(screen.reader());
        if let Some(hit) = self.hit
            && ranges.try_reserve(1).is_ok()
        {
            ranges.push(hit);
        }
        screen.set_highlights(ranges);
    }

    // A fragment jump can stay on the same page. Mark the destination
    // briefly using the same transient range as a search result.
    pub(super) fn show_destination(&mut self, screen: &mut ReaderScreen<'_>) {
        let position = screen.anchor();
        let reader = screen.reader();
        let Some(start) = (position.byte_offset as usize).checked_sub(reader.page_range().start)
        else {
            return;
        };
        let Some(line) = reader
            .page_text()
            .get(start..)
            .and_then(|s| s.lines().next())
        else {
            return;
        };
        let len = line.char_indices().nth(48).map_or(line.len(), |(i, _)| i);
        if len > 0 {
            self.hit = Some((position, position.byte_offset + len as u64));
            self.refresh(screen);
        }
    }

    pub fn clear(&mut self, screen: &mut ReaderScreen<'_>) {
        self.message = None;
        let selected = self.marks.clear();
        if self.hit.take().is_some() || selected {
            self.refresh(screen);
        }
    }

    pub fn record(&mut self, from: ReadingPosition, screen: &mut ReaderScreen<'_>) {
        self.history.record(from, screen.anchor());
        self.clear(screen);
    }

    pub(super) fn next_filter(&self) -> Filter {
        Filter::TABS[(self.filter as usize + 1) % Filter::TABS.len()]
    }
    fn selected_mark(&self) -> Option<usize> {
        self.filter
            .rows(self.marks.entries())
            .nth(self.mark_index)
            .map(|(i, _)| i)
    }
    fn rows(&self, frame: &Frame, scale: u16) -> usize {
        if self.showing_marks()
            && let Some(layout) = self.layout.get()
        {
            return layout.rows;
        }
        list::Layout::new(frame, scale).rows
    }

    fn count(&self) -> usize {
        if self.editing() {
            self.find.hits().len()
        } else {
            self.filter.rows(self.marks.entries()).count()
        }
    }
    fn index(&self) -> usize {
        if self.editing() {
            self.find.cursor
        } else {
            self.mark_index
        }
    }
    fn focus(&mut self, index: usize) {
        let index = index.min(self.count().saturating_sub(1));
        if self.editing() {
            self.find.cursor = index;
        } else {
            self.mark_index = index;
        }
    }

    fn dismiss(&mut self, cancel_search: bool) {
        self.message = None;
        self.find.dismiss(cancel_search);
        self.panel = None;
    }
}

impl<S: super::DesktopStore<Error: Display>, F: EventSink> ReadingView<'_, S, F> {
    pub(super) fn advance_find(&mut self) -> bool {
        let find = &mut self.tools.find;
        if !self.session.accepts_input()
            || self.session.occluded()
            || self.recovery.prompt.is_some()
        {
            find.follow = false;
        }
        let changed = find.advance(self.screen.reader());
        if find.follow && !find.waiting() && self.tools.panel == Some(Panel::Find) {
            find.follow = false;
            if let Some(&SearchHit { start, end, .. }) = find.hits().get(find.cursor) {
                self.go_to_passage(start, Some(end));
            }
        }
        changed
    }

    fn feedback(&mut self, message: &'static str) -> Change {
        self.tools.message = Some(message);
        Change::Redraw
    }

    fn close_tools(&mut self) -> Change {
        self.tools.dismiss(self.tools.editing());
        self.overlay_changed(Change::Closed)
    }

    pub(super) fn go_to_passage(&mut self, position: ReadingPosition, end: Option<u64>) -> Change {
        let previous = self.screen.anchor();
        let changed = previous != position;
        if changed && !matches!(self.screen.restore(position), Ok(true)) {
            return self.feedback("Passage unavailable");
        }
        let closing = self.tools.open();
        // Follow an early result without losing the rest of the matches.
        // Escape cancels a running scan, but accepting a match completes it.
        self.tools.dismiss(false);
        self.tools.record(previous, &mut self.screen);
        self.tools.hit = end.map(|end| (position, end));
        self.tools.refresh(&mut self.screen);
        if changed {
            let _ = self.apply(Change::Redraw, self.session.jumped());
        }
        if closing {
            self.overlay_changed(Change::Closed)
        } else {
            Change::Redraw
        }
    }

    fn history_move(&mut self, direction: Input) -> Change {
        let from = self.screen.anchor();
        match self
            .tools
            .history
            .navigate(direction, from, |to| self.screen.restore(to))
        {
            Ok(true) => {
                self.tools.clear(&mut self.screen);
                let to = self.screen.anchor();
                if to == from {
                    return Change::Redraw;
                }
                // Returning after reflow can put the match in the middle of
                // the page. Restore its highlight without restarting Find.
                if let Some(hit) = self.tools.find.hits().iter().find(|hit| hit.start == to) {
                    self.tools.hit = Some((to, hit.end));
                    self.tools.refresh(&mut self.screen);
                }
                self.apply(Change::Redraw, self.session.jumped())
            }
            _ => self.feedback("No passage available"),
        }
    }

    pub(super) fn reader_action(&mut self, action: Action, frame: &Frame) -> Change {
        if !self.session.accepts_input() || self.session.occluded() {
            return Change::None;
        }
        if let Action::EditNote(edit) = action {
            return self.note_edit(edit);
        }
        if self.tools.note_open() {
            return match action {
                Action::Drag(from, to) => self.note_drag(from, to, frame),
                _ => Change::None,
            };
        }
        if self.tools.open() {
            return match (self.tools.panel, action) {
                (Some(Panel::Marks), Action::PassageFilter(filter)) => {
                    self.tools.filter = filter;
                    self.tools.mark_index = 0;
                    self.tools.message = None;
                    Change::Redraw
                }
                (Some(Panel::Marks), Action::Remove) if self.tools.count() > 0 => {
                    self.tools.panel = Some(Panel::Remove);
                    Change::Redraw
                }
                (Some(Panel::Find), Action::Find) => {
                    self.tools.find.follow = false;
                    self.tools.find.replace = true;
                    Change::Redraw
                }
                (Some(Panel::Find), Action::Match(input)) => {
                    self.tool_command(Command::Turn(input), frame)
                }
                (Some(Panel::Marks | Panel::Remove), Action::Marks) => self.close_tools(),
                _ => Change::None,
            };
        }
        if !self.session.visible() || self.menu_open() {
            return Change::None;
        }
        let reader = self.screen.reader();
        self.tools.message = None;
        match action {
            Action::Find | Action::Marks => {
                self.tools.clear(&mut self.screen);
                self.tools.panel = Some(if action == Action::Find {
                    let find = &mut self.tools.find;
                    find.field.focus();
                    find.replace = !find.field.query().is_empty();
                    if find.scan.is_none() {
                        find.restart();
                    }
                    Panel::Find
                } else {
                    self.tools.mark_index = 0;
                    self.tools.filter = Filter::All;
                    self.tools.layout.set(None);
                    Panel::Marks
                });
                return self.overlay_changed(Change::Opened);
            }
            Action::Advanced => {
                let Some(types) = self.typography else {
                    return Change::None;
                };
                self.tools.clear(&mut self.screen);
                self.advanced = Some(crate::typography::Advanced::open(types, &self.screen));
                return self.overlay_changed(Change::Opened);
            }
            Action::History(input) => return self.history_move(input),
            Action::Match(input) => {
                let n = self.tools.find.hits().len();
                if n == 0 {
                    return self.reader_action(Action::Find, frame);
                }
                let find = &mut self.tools.find;
                find.navigate(input, 1, true);
                if find.waiting() {
                    find.advance(self.screen.reader());
                }
                if find.waiting() || find.hits().is_empty() {
                    // A backward replay can take many ticks. Allow Escape
                    // before the jump and never navigate from a hidden scan.
                    find.follow = find.waiting();
                    find.field.focus();
                    self.tools.panel = Some(Panel::Find);
                    return self.overlay_changed(Change::Opened);
                }
                let SearchHit { start, end, .. } = find.hits()[find.cursor];
                return self.go_to_passage(start, Some(end));
            }
            Action::Bookmark => {
                self.tools.message = Some(match self.tools.marks.toggle_bookmark(&self.screen) {
                    Ok(true) => "Bookmark added",
                    Ok(false) => "Bookmark removed",
                    Err(message) => message,
                });
            }
            Action::Copy => {
                let Some(text) = self.tools.marks.selected(reader) else {
                    return Change::None;
                };
                return self.feedback(copy(text).err().unwrap_or("Selection copied"));
            }
            Action::Select => {
                if !self.tools.marks.begin(reader) {
                    return Change::None;
                }
                self.tools.hit = None;
            }
            Action::Drag(from, to) => {
                if !self.tools.marks.drag(reader, from, to) {
                    return Change::None;
                }
                self.tools.hit = None;
            }
            Action::Extend(input) => {
                if self.tools.marks.selected(reader).is_none() {
                    self.tools.marks.begin(reader);
                }
                return self.step_passage(input, true);
            }
            Action::Highlight => {
                self.tools.message = Some(
                    self.tools
                        .marks
                        .highlight(reader)
                        .err()
                        .unwrap_or("Highlight saved"),
                );
            }
            Action::Remove | Action::PassageFilter(_) | Action::EditNote(_) => return Change::None,
        }
        self.tools.refresh(&mut self.screen);
        Change::Redraw
    }

    fn step_passage(&mut self, input: Input, extend: bool) -> Change {
        let before = self.screen.anchor();
        self.tools.hit = None;
        self.tools.message = self.tools.marks.step(&mut self.screen, input, extend).err();
        self.tools.refresh(&mut self.screen);
        if self.screen.anchor() != before {
            // An actual page boundary was crossed. Keep the live selection
            // and account for this navigation exactly once.
            return self.apply(Change::Redraw, self.session.jumped());
        }
        Change::Redraw
    }

    pub(super) fn selection_command(&mut self, command: Command, frame: &Frame) -> Option<Change> {
        let reader = self.screen.reader();
        if self.tools.marks.selected(reader).is_none() {
            if command == Command::Back && self.tools.hit.is_some() {
                self.tools.clear(&mut self.screen);
                return Some(Change::Redraw);
            }
            return None;
        }
        match command {
            Command::Back => self.tools.clear(&mut self.screen),
            Command::Select => return Some(self.reader_action(Action::Highlight, frame)),
            Command::Left | Command::Up | Command::Right | Command::Down => {
                let direction = if matches!(command, Command::Left | Command::Up) {
                    Input::Previous
                } else {
                    Input::Next
                };
                return Some(self.step_passage(direction, false));
            }
            _ => return None,
        }
        Some(Change::Redraw)
    }

    pub(super) fn find_input(&mut self, key: &Key, frame: &Frame) -> Change {
        if !self.tools.editing() || self.session.occluded() || !self.session.accepts_input() {
            return Change::None;
        }
        if self.tools.note_open() {
            return self.note_input(key);
        }
        let command = match key {
            Key::Named(NamedKey::Escape) => Command::Back,
            Key::Named(NamedKey::Enter) => Command::Select,
            Key::Named(NamedKey::ArrowDown | NamedKey::Tab) => Command::Down,
            Key::Named(NamedKey::ArrowUp) => Command::Up,
            Key::Named(NamedKey::PageUp) => Command::Left,
            Key::Named(NamedKey::PageDown) => Command::Right,
            _ => {
                self.tools.find.edit(key);
                self.tools.message = None;
                return Change::Redraw;
            }
        };
        self.tool_command(command, frame)
    }

    pub(super) fn tool_command(&mut self, command: Command, frame: &Frame) -> Change {
        if self.tools.note_open() {
            return match command {
                Command::Back => self.finish_note(false),
                Command::Select => self.finish_note(true),
                _ => Change::None,
            };
        }
        if self.tools.panel == Some(Panel::Remove) {
            match command {
                Command::Select => {
                    let Some(index) = self.tools.selected_mark() else {
                        return Change::None;
                    };
                    if let Err(message) = self.tools.marks.remove(index) {
                        self.tools.panel = Some(Panel::Marks);
                        return self.feedback(message);
                    }
                    self.tools.refresh(&mut self.screen);
                    self.tools.focus(self.tools.mark_index);
                }
                Command::Back => {}
                _ => return Change::None,
            }
            self.tools.panel = Some(Panel::Marks);
            return Change::Redraw;
        }
        if command == Command::Back {
            return self.close_tools();
        }
        let n = self.tools.count();
        if n == 0 {
            return Change::None;
        }
        let i = self.tools.index();
        let rows = self.tools.rows(frame, self.screen.scale_percent());
        if self.tools.editing() {
            let find = &mut self.tools.find;
            find.follow = false;
            match command {
                Command::Select if !find.waiting() => {
                    let SearchHit { start, end, .. } = find.hits()[i];
                    return self.go_to_passage(start, Some(end));
                }
                Command::Up | Command::Turn(Input::Previous) => {
                    find.navigate(Input::Previous, 1, true)
                }
                Command::Down | Command::Turn(Input::Next) => find.navigate(Input::Next, 1, true),
                Command::Left => find.navigate(Input::Previous, rows, false),
                Command::Right => find.navigate(Input::Next, rows, false),
                _ => return Change::None,
            }
            if find.waiting() {
                find.advance(self.screen.reader());
            }
            return Change::Redraw;
        }
        match command {
            Command::Select => {
                let Some(index) = self.tools.selected_mark() else {
                    return Change::None;
                };
                let mark = &self.tools.marks.entries()[index].mark;
                return self.go_to_passage(mark.start, mark.end);
            }
            Command::Up | Command::Turn(Input::Previous) => self.tools.focus((i + n - 1) % n),
            Command::Down | Command::Turn(Input::Next) => self.tools.focus((i + 1) % n),
            Command::Left => self.tools.focus(i.saturating_sub(rows)),
            Command::Right => self.tools.focus(i + rows),
            _ => return Change::None,
        }
        Change::Redraw
    }

    pub(super) fn tool_touch(&mut self, gesture: Gesture, frame: &Frame) -> Change {
        if self.tools.note_open() {
            return self.note_touch(gesture, frame);
        }
        if self.tools.passage_panel()
            && let Some(layout) = self.tools.layout.get()
            && let Gesture::Tap(x, y) = gesture
        {
            return self.passage_tap(layout, frame, x, y);
        }
        let geometry = list::Layout::new(frame, self.screen.scale_percent());
        let command = match gesture {
            Gesture::Tap(x, y) => {
                let x = usize::from(x);
                let y = usize::from(y);
                #[cfg(target_os = "macos")]
                if self.tools.showing_marks()
                    && self.tools.count() > 0
                    && y >= geometry.unit * 3
                    && y < geometry.unit * 6
                    && x >= frame.width().saturating_sub(6 * geometry.unit)
                {
                    self.tools.export_requested = true;
                    return Change::Redraw;
                }
                if self.tools.panel == Some(Panel::Remove) {
                    if y < geometry.footer {
                        return Change::None;
                    }
                    if x >= frame.width() / 2 {
                        Command::Select
                    } else {
                        Command::Back
                    }
                } else if y < geometry.unit * 3
                    && x > frame.width().saturating_sub(geometry.unit * 5)
                {
                    Command::Back
                } else if y >= geometry.footer && self.tools.editing() && x >= frame.width() / 2 {
                    Command::Select
                } else if y >= geometry.footer
                    && self.tools.showing_marks()
                    && self.tools.count() > 0
                    && x >= frame.width() / 3
                    && x < 2 * frame.width() / 3
                {
                    return self.edit_note();
                } else if y >= geometry.footer && !self.tools.editing() && x < frame.width() / 2 {
                    if self.tools.count() == 0 {
                        Command::Back
                    } else {
                        Command::Select
                    }
                } else if y >= geometry.footer && !self.tools.editing() && x >= frame.width() / 2 {
                    return self.reader_action(Action::Remove, frame);
                } else if let Some(row) = geometry.row(y) {
                    let index = self.tools.index() / geometry.rows * geometry.rows + row;
                    if index >= self.tools.count() {
                        return Change::None;
                    }
                    self.tools.find.dismiss(false);
                    self.tools.focus(index);
                    Command::Select
                } else {
                    return Change::None;
                }
            }
            Gesture::Swipe(Direction::Up | Direction::Left) => Command::Right,
            Gesture::Swipe(Direction::Down | Direction::Right) => Command::Left,
            _ => return Change::None,
        };
        self.tool_command(command, frame)
    }
}
