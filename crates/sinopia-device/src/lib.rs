//! Shared tools for a single displayed book. The host routes commands,
//! acknowledges a successful frame, and supplies a writable state root.
pub mod activity;
pub mod annotations;
#[cfg(feature = "covers")]
pub mod artwork;
mod history;
mod lexicon;
mod menu;
pub mod overview;
pub mod shelf;
pub mod typography;
pub mod validate;
pub mod x4_cover;

use history::Tracker;
use lexicon::Lexicon;
use menu::{Items, Panel};
use sinopia_core::{
    BookId, Frame, ReadingPosition, TextError, TextReader, View,
    controls::{Cause, Change, Command, ReadingEvent},
    dictionary::DictionaryOverlay,
    touch::Gesture,
};
use sinopia_statistics::Totals;
pub use sinopia_statistics::{PageInterval, PageTimer};
use std::{path::Path, time::Instant};

pub struct Tools {
    panel: Panel,
    tracker: Tracker,
    lexicon: Lexicon,
    overlay: DictionaryOverlay,
    started: Instant,
}

impl Tools {
    /// Count discovered StarDict slots, including named folders. This
    /// does not open the dictionary data or start validating an index.
    pub fn dictionary_count(&self) -> std::io::Result<usize> {
        use sinopia_core::dictionary::SlotSelection;
        Ok(match self.lexicon.slots()? {
            SlotSelection::Missing => 0,
            SlotSelection::Open(_) => 1,
            SlotSelection::Choose(picker) => picker.slots().len(),
        })
    }

    /// Supply the state directory itself (e.g. /sdcard/Sinopia).
    pub fn new(root: Option<&Path>) -> Self {
        Self {
            panel: Panel::default(),
            tracker: Tracker::new(root),
            lexicon: Lexicon::new(root),
            overlay: DictionaryOverlay::default(),
            started: Instant::now(),
        }
    }

    /// Forward already acknowledged events including Open, Hidden, Shown,
    /// Turn, Reflow and Close. Never forward failed presentation attempts.
    pub fn event(&mut self, book: BookId, position: ReadingPosition, cause: Cause) {
        self.credited_event(book, position, cause);
    }

    /// Return only new active milliseconds from this opening. Restoring a
    /// previous checkpoint must never create a reading interval.
    pub fn credited_event(&mut self, book: BookId, position: ReadingPosition, cause: Cause) -> u64 {
        let before = self.tracker.activity().active_ms;
        if matches!(cause, Cause::Open | Cause::Close) && self.active() {
            self.dismiss();
        }
        if cause == Cause::Open {
            self.started = Instant::now();
        }
        self.tracker.event(ReadingEvent {
            book,
            position,
            cause,
            elapsed: self.started.elapsed(),
        });
        self.tracker.activity().active_ms.saturating_sub(before)
    }

    /// Opt in only on hosts with a trustworthy UTC date. Session time
    /// still comes exclusively from acknowledged, monotonic reading events.
    pub fn enable_calendar(&mut self) {
        self.tracker.enable_calendar();
    }

    pub fn totals(&self) -> Totals {
        self.tracker.totals()
    }

    /// Paint the last acknowledged book and session activity on a portrait
    /// 480×800 Mono1 frame. The host pauses reading before drawing and
    /// handles Back at x=24..456, y=692..756. No clock or storage access.
    pub fn draw_activity(&self, frame: &mut Frame, font: &[u8]) -> std::io::Result<()> {
        activity::draw(
            frame,
            font,
            &self.totals(),
            self.tracker.activity(),
            self.tracker.saved(),
        )
    }

    /// Route a held word on a page or a gesture on the active tools panel.
    /// A touch can finish one small index immediately. Poll only while
    /// `loading()` remains true, including before a large set is opened.
    pub fn touch(
        &mut self,
        gesture: Gesture,
        reader: &TextReader<'_>,
        frame: &Frame,
        font: &[u8],
    ) -> Change {
        let change = self.route_touch(gesture, reader, frame, font);
        self.start_pending(reader, change)
    }

    pub fn define_selection(
        &mut self,
        reader: &TextReader<'_>,
        selection: &sinopia_core::selection::Selection,
    ) -> Change {
        if self.active() || self.overlay.open_selection(reader, selection) != Change::Opened {
            return Change::None;
        }
        self.panel = Panel::dictionary(&self.lexicon);
        self.start_pending(reader, Change::Opened)
    }

    fn start_pending(&mut self, reader: &TextReader<'_>, change: Change) -> Change {
        // Collapse a short lookup into the frame already requested by a
        // hold or source tap. Keep Opened so visibility changes exactly once.
        // Ignored gestures on the checking panel must never advance a job.
        if matches!(change, Change::Opened | Change::Redraw)
            && let Panel::Loading(slot) = self.panel
        {
            let result = self.lexicon.start_touch(slot);
            self.dictionary_result(reader, result);
        }
        change
    }

    fn route_touch(
        &mut self,
        gesture: Gesture,
        reader: &TextReader<'_>,
        frame: &Frame,
        font: &[u8],
    ) -> Change {
        let key = match self.panel {
            Panel::Closed => {
                if let Gesture::Hold(x, y) = gesture
                    && self.overlay.open_at(reader, x, y) == Change::Opened
                {
                    self.panel = Panel::dictionary(&self.lexicon);
                    return Change::Opened;
                }
                return Change::None;
            }
            Panel::Dictionary => {
                if let Some(picker) = self.overlay.switch_source(reader, frame, gesture) {
                    // Release the current sparse index and handles before
                    // choosing another source for the same held word.
                    self.lexicon.cancel();
                    self.panel = Panel::Choose(picker);
                    return Change::Redraw;
                }
                self.overlay.touch_command(reader, frame, gesture)
            }
            _ => self.panel.touch_command(frame, gesture, &self.tracker),
        };
        match key {
            Some(key) => self.command(key, reader, frame, font),
            None => Change::None,
        }
    }

    /// Native panels borrow the same selection, result and numbered-slot snapshot.
    pub fn dictionary(&self) -> Option<&DictionaryOverlay> {
        (self.panel == Panel::Dictionary).then_some(&self.overlay)
    }

    pub fn toggle_full_entry(&mut self) -> Change {
        if self.panel != Panel::Dictionary {
            return Change::None;
        }
        self.overlay.toggle_full_entry()
    }

    pub fn turn_definition(
        &mut self,
        page: sinopia_core::dictionary::DefinitionPage,
        key: Command,
    ) -> Change {
        if self.panel != Panel::Dictionary {
            return Change::None;
        }
        self.overlay.turn_definition(page, key)
    }

    /// A direct source tab follows the same validation path as the slot menu.
    pub fn dictionary_source(&mut self, reader: &TextReader<'_>, row: usize) -> Change {
        let Some(mut picker) = self.dictionary().and_then(DictionaryOverlay::sources) else {
            return Change::None;
        };
        if picker.focus() == row || !picker.focus_row(row) || !self.overlay.reselect() {
            return Change::None;
        }
        self.lexicon.cancel();
        self.overlay.set_sources(picker);
        self.panel = Panel::Loading(lexicon::Load::Slot(picker.slots()[row]));
        self.start_pending(reader, Change::Redraw)
    }

    /// The X4 daily reader has a persistent marks editor. Other hosts
    /// do not advertise its controls.
    pub fn enable_dictionary_highlights(&mut self) {
        self.overlay.enable_highlights()
    }
    pub fn dictionary_highlight(
        &self,
        reader: &TextReader<'_>,
        frame: &Frame,
        g: Gesture,
    ) -> Option<sinopia_core::selection::Selection> {
        if self.panel != Panel::Dictionary {
            return None;
        }
        self.overlay.highlight(reader, frame, g)
    }

    pub fn active(&self) -> bool {
        self.panel != Panel::Closed
    }

    pub fn loading(&self) -> bool {
        matches!(self.panel, Panel::Loading(_))
    }

    pub fn open(&mut self) -> Change {
        self.menu(Items::Basic)
    }

    /// Only hosts that handle both requests should offer the extra rows.
    pub fn open_with_links(&mut self, can_return: bool) -> Change {
        self.menu(if can_return {
            Items::LinksAndReturn
        } else {
            Items::Links
        })
    }

    pub fn open_connected(&mut self, can_return: bool) -> Change {
        self.menu(Items::Connected(can_return))
    }

    pub fn take_orbit_request(&mut self) -> bool {
        self.take_request(Panel::RequestOrbit)
    }

    fn menu(&mut self, items: Items) -> Change {
        if self.active() {
            return Change::None;
        }
        self.panel = Panel::Menu(0, items);
        Change::Opened
    }

    /// After a Redraw, transfer the existing overlay to the host without
    /// briefly marking the reading page visible or repainting it.
    pub fn take_links_request(&mut self) -> bool {
        self.take_request(Panel::RequestLinks)
    }

    /// The adapter restores the prior position before resuming reading.
    pub fn take_return_request(&mut self) -> bool {
        self.take_request(Panel::RequestReturn)
    }

    fn take_request(&mut self, request: Panel) -> bool {
        if self.panel != request {
            return false;
        }
        self.dismiss();
        true
    }

    fn dismiss(&mut self) -> Change {
        self.lexicon.cancel();
        self.overlay = DictionaryOverlay::default();
        self.panel = Panel::Closed;
        Change::Closed
    }

    /// Poll one bounded validation batch. Redraw only on completion.
    pub fn advance(&mut self, reader: &TextReader<'_>) -> Change {
        let Panel::Loading(slot) = self.panel else {
            return Change::None;
        };
        let result = self.lexicon.step(slot);
        self.dictionary_result(reader, result)
    }

    fn dictionary_result(
        &mut self,
        reader: &TextReader<'_>,
        result: Result<bool, &'static str>,
    ) -> Change {
        match result {
            Ok(false) => return Change::None,
            // Only a hold opens the selection before source choice and
            // validation. Menu entry still begins at the first word.
            Ok(true) if self.overlay.is_open() => self
                .overlay
                .lookup_selected(reader, |word| self.lexicon.lookup(word)),
            Ok(true) => self.overlay.open(reader),
            Err(message) => self.overlay.message_at_selection(message),
        };
        self.panel = Panel::Dictionary;
        Change::Redraw
    }

    /// Feed the returned transition into Session::changed. No command here
    /// can modify the underlying reader, progress or typography.
    pub fn command(
        &mut self,
        key: Command,
        reader: &TextReader<'_>,
        frame: &Frame,
        font: &[u8],
    ) -> Change {
        if !self.active() {
            return Change::None;
        }
        if key == Command::Back {
            return self.dismiss();
        }
        if self.panel == Panel::Dictionary {
            let change = self
                .overlay
                .command(key, reader, frame, font, |word| self.lexicon.lookup(word));
            return match change {
                Some(Change::Closed) => self.dismiss(),
                other => other.unwrap_or(Change::None),
            };
        }
        let next = self.panel.next(key, &self.lexicon);
        if let (Panel::Choose(picker), Panel::Loading(_)) = (self.panel, next) {
            self.overlay.set_sources(picker);
        }
        if next == self.panel {
            return Change::None;
        }
        if next == Panel::Closed {
            return self.dismiss();
        }
        self.panel = next;
        Change::Redraw
    }

    /// Return false if the host should draw its regular page or Aa menu.
    pub fn draw(
        &self,
        reader: &TextReader<'_>,
        frame: &mut Frame,
        font: &[u8],
    ) -> Result<bool, TextError> {
        match self.panel {
            Panel::Closed => Ok(false),
            Panel::Dictionary => self.overlay.draw(reader, frame, font),
            panel => {
                // A hold selects the word before choosing a source or
                // checking its index. Paint that selection in the same
                // frame as the panel, with no intermediate page refresh.
                if !self.overlay.draw(reader, frame, font)? {
                    reader.render(frame);
                }
                panel.draw(
                    self.overlay.selected_word(reader),
                    frame,
                    font,
                    (
                        &self.tracker.totals(),
                        self.tracker.activity(),
                        self.tracker.saved(),
                    ),
                    &self.lexicon,
                )?;
                Ok(true)
            }
        }
    }
}
