//! Bounded Find windows. Forward navigation continues the decoder. Previous
//! windows replay the same query without collecting a book-sized index.
use crate::library::search::Search as Field;
use sinopia_core::{Input, Search, SearchError, SearchHit, TextReader};
use std::time::{Duration, Instant};
use winit::keyboard::{Key, NamedKey};

#[derive(Clone, Copy)]
enum Goal {
    At(usize, bool), // absolute, zero-based ordinal and wrap at EOF
    Last,
}

#[derive(Default)]
pub(super) struct Find {
    pub field: Field,
    pub scan: Option<Search>,
    running: bool,
    error: Option<String>,
    pub replace: bool,
    pub cursor: usize,
    pub base: usize,
    goal: Option<Goal>,
    pub follow: bool,
}

impl Find {
    pub fn hits(&self) -> &[SearchHit] {
        self.scan.as_ref().map_or(&[], Search::results)
    }

    pub fn status(&self) -> String {
        let n = self.hits().len();
        if let Some(error) = &self.error {
            return error.clone();
        }
        let ordinal = self.base + self.cursor + 1;
        match self.goal {
            Some(Goal::Last) => return "Finding last match…   ·   Esc to cancel".into(),
            Some(Goal::At(i, _)) => return format!("Finding match {}…   ·   Esc to cancel", i + 1),
            _ => (),
        }
        if self.running {
            format!("Searching…    {} matches", self.base + n)
        } else if self.scan.as_ref().is_some_and(Search::truncated) {
            format!("Match {ordinal} of {}+   ·   ↓ for more", self.base + n)
        } else if n == 0 && self.scan.is_some() {
            "No matches".into()
        } else if n == 0 {
            String::new()
        } else {
            format!("Match {ordinal} of {}", self.base + n)
        }
    }

    pub fn waiting(&self) -> bool {
        self.goal.is_some()
    }

    pub fn dismiss(&mut self, cancel: bool) {
        self.follow = false;
        self.goal = None;
        if cancel && self.running {
            self.scan = None;
            self.running = false;
            self.cursor = 0;
            self.base = 0;
        }
    }

    pub fn restart(&mut self) {
        self.dismiss(true);
        self.start(0);
    }

    fn start(&mut self, base: usize) {
        self.cursor = 0;
        self.base = base;
        self.error = None;
        self.scan = match Search::paged(self.field.query(), base) {
            Ok(scan) => Some(scan),
            Err(SearchError::Empty) => None,
            Err(e) => {
                self.error = Some(e.to_string());
                None
            }
        };
        self.running = self.scan.is_some();
    }

    pub fn edit(&mut self, key: &Key) {
        self.follow = false;
        let replace = std::mem::take(&mut self.replace)
            && matches!(
                key,
                Key::Character(_)
                    | Key::Named(NamedKey::Space | NamedKey::Backspace | NamedKey::Delete)
            );
        if replace {
            self.field.edit(&Key::Named(NamedKey::Clear));
        }
        if self.field.edit(key) || replace {
            self.restart();
        }
    }

    pub fn navigate(&mut self, input: Input, distance: usize, wrap: bool) {
        let current = self.base + self.cursor;
        self.goal = Some(match input {
            Input::Previous if current == 0 && wrap => Goal::Last,
            Input::Previous => Goal::At(current.saturating_sub(distance), false),
            Input::Next => Goal::At(current.saturating_add(distance), wrap),
        });
        self.resolve();
    }

    /// Navigation is relative to the whole book. Single steps wrap at the
    /// two ends; paging clamps to them. No seek reads the source here.
    fn resolve(&mut self) {
        let Some(goal) = self.goal else { return };
        let n = self.hits().len();
        if let Goal::At(i, _) = goal {
            if i < self.base {
                self.start(i / Search::MAX_RESULTS * Search::MAX_RESULTS);
                return;
            }
            if i - self.base < n {
                self.cursor = i - self.base;
                self.goal = None;
                return;
            }
        }
        if self.running {
            return;
        }
        if self.scan.as_mut().is_some_and(Search::next_batch) {
            self.base += n;
            self.cursor = 0;
            self.running = true;
            if matches!(goal, Goal::At(i, _) if i == self.base) {
                self.goal = None;
            }
        } else if matches!(goal, Goal::At(_, true)) && self.base > 0 {
            self.goal = Some(Goal::At(0, false));
            self.start(0);
        } else {
            self.cursor = if matches!(goal, Goal::At(_, true)) {
                0
            } else {
                n.saturating_sub(1)
            };
            self.goal = None;
        }
    }

    // At most 32 bounded source blocks per paint with a time check between
    // blocks. An off-screen scan may fill its current batch but never turn.
    pub fn advance(&mut self, reader: &TextReader<'_>) -> bool {
        if !self.running {
            return false;
        }
        let start = Instant::now();
        for _ in 0..32 {
            let Some(scan) = &mut self.scan else { break };
            match scan.advance(reader) {
                Ok(done) => {
                    self.running = !done;
                    self.resolve();
                    if !self.running || start.elapsed() >= Duration::from_millis(6) {
                        break;
                    }
                }
                Err(e) => {
                    self.error = Some(format!("Search stopped · {e}"));
                    self.dismiss(true);
                    break;
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        DEFAULT_FONT,
        progress::{EventSink, ReadingView},
        window::{ReaderAction, Shortcut, WindowView},
    };
    use sinopia_core::{
        Frame, ProgressStore, TextStyle,
        controls::{Cause, Change, Command, ReaderScreen, ReadingEvent},
    };
    use sinopia_storage::MemoryProgressStore;

    #[derive(Default)]
    struct Events(Vec<Cause>);
    impl EventSink for Events {
        fn receive(&mut self, event: ReadingEvent) {
            self.0.push(event.cause);
        }
    }

    type Reader = ReadingView<'static, MemoryProgressStore, Events>;
    fn setup(query: &str, text: String) -> (Frame, Reader) {
        let frame = Frame::new(480, 800, 384000).unwrap();
        let reader = TextReader::new(text, DEFAULT_FONT, &frame, TextStyle::new(24)).unwrap();
        let mut view = ReadingView::new(
            ReaderScreen::new(reader, DEFAULT_FONT, 24),
            Some(MemoryProgressStore::default()),
            false,
            None,
            Events::default(),
        )
        .unwrap();
        view.lifecycle(Cause::Open);
        assert_eq!(view.shortcut(Shortcut::Search, &frame), Change::Opened);
        view.search_key(&Key::Character(query.into()), &frame);
        while view.advance() {}
        (frame, view)
    }

    #[test]
    fn canonical_find_selects_original_utf8_and_saves_only_the_jump() {
        let text = "Before CAFÉ and cafe\u{301} after";
        for query in ["café", "CAFE\u{301}"] {
            let (frame, mut view) = setup(query, text.to_owned());
            let id = view.screen.reader().book_id();
            assert_eq!(view.tools.find.status(), "Match 1 of 2");
            view.command(Command::Down, &frame);
            assert_eq!(view.store.as_ref().unwrap().load(id).unwrap(), None);
            assert_eq!(view.command(Command::Select, &frame), Change::Closed);
            let (start, end) = view.tools.hit.unwrap();
            assert_eq!(
                &text[start.byte_offset as usize..end as usize],
                "cafe\u{301}"
            );
            assert_eq!(view.screen.anchor(), start);
            assert_eq!(view.store.as_ref().unwrap().load(id).unwrap(), Some(start));
            assert_eq!(
                view.events.0.iter().filter(|c| **c == Cause::Jump).count(),
                1
            );
            assert!(!view.events.0.contains(&Cause::Turn));
        }
    }

    #[test]
    fn excessive_combining_marks_do_not_grow_the_search_or_hide_later_hits() {
        let text = format!("cafe{} and Café", "\u{301}".repeat(128 << 10));
        let end = text.len() as u64;
        let frame = Frame::new(480, 800, 384000).unwrap();
        let reader = TextReader::new(text, DEFAULT_FONT, &frame, TextStyle::new(24)).unwrap();
        // Includes all Rust heap allocated by the scan on this thread.
        // Excludes the source and reader, stack, allocator overhead and OS.
        let peak = allocation_counter::measure(|| {
            let mut scan = Search::new("café").unwrap();
            while !scan.advance(&reader).unwrap() {}
            assert_eq!(scan.results().len(), 1);
            assert_eq!(scan.results()[0].end, end);
        });
        assert!(peak.bytes_max < 8192, "{peak:?}");
    }

    #[test]
    fn absolute_ordinals_across_find_and_reader_boundaries_record_only_explicit_jumps() {
        let (frame, mut view) = setup("Tide", "tide ".repeat(300));
        let id = view.screen.reader().book_id();
        for _ in 1..300 {
            view.command(Command::Down, &frame);
            while view.advance() {}
        }
        assert_eq!(view.tools.find.status(), "Match 300 of 300");
        assert_eq!(view.store.as_ref().unwrap().load(id).unwrap(), None);
        assert_eq!(view.command(Command::Select, &frame), Change::Closed);
        let next = Shortcut::Reader(ReaderAction::Match(Input::Next));
        let prev = Shortcut::Reader(ReaderAction::Match(Input::Previous));
        for (key, index) in [(next, 0), (prev, 299)] {
            view.shortcut(key, &frame);
            while view.advance() {}
            assert!(!view.menu_open());
            assert_eq!(view.screen.anchor().byte_offset, index * 5);
        }
        for index in (255..299).rev() {
            view.shortcut(
                Shortcut::Reader(ReaderAction::Match(Input::Previous)),
                &frame,
            );
            while view.advance() {}
            assert_eq!(view.screen.anchor().byte_offset, index * 5);
        }
        view.shortcut(Shortcut::Reader(ReaderAction::Match(Input::Next)), &frame);
        while view.advance() {}
        assert_eq!(view.screen.anchor().byte_offset, 256 * 5);
        assert_eq!(
            view.store.as_ref().unwrap().load(id).unwrap(),
            Some(view.screen.anchor())
        );
        assert_eq!(
            view.events.0.iter().filter(|c| **c == Cause::Jump).count(),
            48
        );
        assert!(!view.events.0.contains(&Cause::Turn));
        view.shortcut(Shortcut::Search, &frame);
        assert_eq!(view.tools.find.status(), "Match 257 of 300");
        view.search_key(&Key::Character("Tide".into()), &frame);
        while view.advance() {}
        assert_eq!(view.tools.find.base, 0);
        assert_eq!(view.tools.find.cursor, 0);
    }

    #[test]
    fn escape_cancels_wrapped_previous_before_a_late_jump() {
        let (frame, mut view) = setup("x", "x".repeat(20000));
        view.command(Command::Select, &frame);
        let before = view.screen.anchor();
        assert_eq!(
            view.shortcut(
                Shortcut::Reader(ReaderAction::Match(Input::Previous)),
                &frame
            ),
            Change::Opened
        );
        assert!(view.tools.find.waiting());
        view.command(Command::Back, &frame);
        while view.advance() {}
        assert_eq!(view.screen.anchor(), before);
        assert!(!view.events.0.contains(&Cause::Jump));
        assert_eq!(view.tools.find.hits(), []);
    }

    #[test]
    fn long_previous_wrap_follows_once_only_while_find_is_active() {
        let (frame, mut view) = setup("x", "x".repeat(20_000));
        view.command(Command::Select, &frame);
        assert_eq!(
            view.shortcut(
                Shortcut::Reader(ReaderAction::Match(Input::Previous)),
                &frame
            ),
            Change::Opened
        );
        while view.advance() {}
        assert_eq!(view.screen.anchor().byte_offset, 19_999);
        assert!(!view.menu_open());
        assert_eq!(
            view.events.0.iter().filter(|c| **c == Cause::Jump).count(),
            1
        );
    }

    #[test]
    fn pages_cross_windows_and_clamp_to_the_ends() {
        let (_, mut view) = setup("tide", "tide ".repeat(300));
        let find = &mut view.tools.find;
        let reader = view.screen.reader();
        for (direction, distance, ordinal) in [
            (Input::Next, 250, 251),
            (Input::Next, 10, 261),
            (Input::Previous, 10, 251),
            (Input::Next, 50, 300),
            (Input::Previous, 300, 1),
        ] {
            find.navigate(direction, distance, false);
            while find.advance(reader) {}
            assert_eq!(find.base + find.cursor + 1, ordinal);
        }
    }

    #[test]
    fn last_match_keeps_only_one_window_and_one_lookahead() {
        let (frame, mut view) = setup("x", "x".repeat(20_000));
        // Only allocations during continuing search on this thread. Excludes
        // reader, first batch, source, file buffers, call stack and OS caches.
        let peak = allocation_counter::measure(|| {
            view.command(Command::Up, &frame);
            while view.advance() {}
        });
        assert!(peak.bytes_max < 128 * 1024, "{peak:?}");
        assert_eq!(view.tools.find.status(), "Match 20000 of 20000");
        assert_eq!(
            view.tools.find.hits().last().unwrap().start.byte_offset,
            19_999
        );
        assert!(!view.events.0.contains(&Cause::Jump));
    }
}
