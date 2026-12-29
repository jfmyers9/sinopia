//! Reading tools use the same in-place, high-contrast list as the Aa menu.
use crate::{
    history::{Activity, Tracker},
    lexicon::{Lexicon, Load},
};
use sinopia_core::{
    Frame, TextError,
    controls::{Command, draw_list},
    dictionary::{SlotPicker, SlotSelection},
    touch::{Direction, Gesture, list_row},
};
use sinopia_statistics::Totals;

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub(super) enum Items {
    Basic,
    Links,
    LinksAndReturn,
    Connected(bool),
}

impl Items {
    fn labels(self) -> &'static [&'static str] {
        match self {
            Self::Connected(false) => &[
                "Statistics",
                "Dictionary",
                "Notes & links",
                "BookOrbit",
                "Back",
            ],
            Self::Connected(true) => &[
                "Statistics",
                "Dictionary",
                "Notes & links",
                "BookOrbit",
                "Return to passage",
                "Back",
            ],
            Self::Basic => &["Statistics", "Dictionary", "Back"],
            Self::Links => &["Statistics", "Dictionary", "Notes & links", "Back"],
            Self::LinksAndReturn => &[
                "Statistics",
                "Dictionary",
                "Notes & links",
                "Return to passage",
                "Back",
            ],
        }
    }
}

const LOADING: [&str; 2] = ["Checking word index…", "Cancel lookup (Back)"];

#[derive(Default, PartialEq, Eq, Clone, Copy, Debug)]
pub(super) enum Panel {
    #[default]
    Closed,
    Menu(usize, Items),
    RequestOrbit,
    RequestLinks,
    RequestReturn,
    Statistics,
    Session,
    Choose(SlotPicker),
    Loading(Load),
    Dictionary,
}

impl Panel {
    pub(super) fn dictionary(lexicon: &Lexicon) -> Self {
        lexicon
            .slots()
            .map_or(Self::Loading(Load::Unreadable), Self::selection)
    }

    fn selection(selection: SlotSelection) -> Self {
        match selection {
            SlotSelection::Choose(picker) => Self::Choose(picker),
            SlotSelection::Open(index) => Self::Loading(Load::Slot(index)),
            // Resolve to setup guidance without opening a file that wasn't
            // in the snapshot. Touch can show it in the opening frame.
            SlotSelection::Missing => Self::Loading(Load::Missing),
        }
    }

    pub(super) fn touch_command(
        &mut self,
        frame: &Frame,
        gesture: Gesture,
        tracker: &Tracker,
    ) -> Option<Command> {
        let (x, y) = match gesture {
            Gesture::Tap(x, y) => (x, y),
            Gesture::Hold(..) => return None,
            Gesture::Swipe(Direction::Right) => return Some(Command::Back),
            Gesture::Swipe(Direction::Up) => return Some(Command::Down),
            Gesture::Swipe(Direction::Down) => return Some(Command::Up),
            Gesture::Swipe(Direction::Left) => return None,
        };
        match self {
            Self::Menu(focus, items) => {
                *focus = list_row(frame, items.labels().len(), x, y)?;
                Some(Command::Select)
            }
            Self::Choose(picker) => {
                let row = list_row(frame, picker.slots().len(), x, y)?;
                picker.focus_row(row).then_some(Command::Select)
            }
            Self::Loading(_) => {
                (list_row(frame, LOADING.len(), x, y)? == 1).then_some(Command::Back)
            }
            Self::Statistics | Self::Session => {
                // Long counters can take two rows. Hit the same final
                // actions as the rendered summary, regardless of wrapping.
                let session = *self == Self::Session;
                let count = statistics(
                    &tracker.totals(),
                    session.then(|| tracker.activity()),
                    tracker.saved(),
                )
                .lines()
                .count();
                match count - list_row(frame, count, x, y)? {
                    1 => Some(Command::Back),
                    2 if session => Some(Command::Up),
                    2 => Some(Command::Down),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub(super) fn next(self, key: Command, lexicon: &Lexicon) -> Self {
        match (self, key) {
            (_, Command::Back) => Self::Closed,
            (Self::Menu(i, items), Command::Up) => Self::Menu(i.saturating_sub(1), items),
            (Self::Menu(i, items), Command::Down) => {
                Self::Menu((i + 1).min(items.labels().len() - 1), items)
            }
            (Self::Menu(0, _), Command::Select) => Self::Statistics,
            (Self::Menu(1, _), Command::Select) => Self::dictionary(lexicon),
            (
                Self::Menu(2, Items::Links | Items::LinksAndReturn | Items::Connected(_)),
                Command::Select,
            ) => Self::RequestLinks,
            (Self::Menu(3, Items::Connected(_)), Command::Select) => Self::RequestOrbit,
            (Self::Menu(4, Items::Connected(true)), Command::Select) => Self::RequestReturn,
            (Self::Menu(3, Items::LinksAndReturn), Command::Select) => Self::RequestReturn,
            (Self::Choose(picker), key) => Self::selection(picker.command(key)),
            (Self::Statistics, Command::Down) => Self::Session,
            (Self::Session, Command::Up) => Self::Statistics,
            (Self::Menu(..) | Self::Statistics | Self::Session, Command::Select) => Self::Closed,
            _ => self,
        }
    }

    pub(super) fn draw(
        self,
        held_word: Option<&str>,
        frame: &mut Frame,
        font: &[u8],
        (totals, activity, saved): (&Totals, Activity, bool),
        lexicon: &Lexicon,
    ) -> Result<(), TextError> {
        match self {
            Self::Menu(i, items) => draw_list(frame, font, "Reading tools", items.labels(), i),
            Self::Statistics | Self::Session => {
                let (title, current) = if self == Self::Session {
                    ("This session", Some(activity))
                } else {
                    ("Book statistics", None)
                };
                let summary = statistics(totals, current, saved);
                // At most five label/value pairs, status and two controls.
                let mut rows = Vec::with_capacity(13);
                rows.extend(summary.lines());
                draw_list(frame, font, title, &rows, rows.len() - 1)
            }
            Self::Choose(picker) => lexicon.labels(|labels| {
                let mut rows = [""; SlotSelection::CAPACITY];
                for (row, &slot) in rows.iter_mut().zip(picker.slots()) {
                    *row = labels[usize::from(slot)];
                }
                draw_list(
                    frame,
                    font,
                    "Choose dictionary",
                    &rows[..picker.slots().len()],
                    picker.focus(),
                )
            }),
            // Validation is indeterminate. Back is handled by Tools, and
            // another Select must not accidentally cancel the lookup.
            Self::Loading(_) => {
                // The panel may cover the selection. Borrow the word for
                // its title, bounded by StarDict's 255-byte headword limit.
                let title = held_word
                    .filter(|word| word.len() <= 255)
                    .unwrap_or("Dictionary");
                draw_list(frame, font, title, &LOADING, 1)
            }
            _ => Ok(()),
        }
    }
}

fn duration(ms: u64) -> String {
    let seconds = ms / 1_000;
    match seconds {
        0 if ms > 0 => "< 1s".into(),
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}

fn statistics(totals: &Totals, current: Option<Activity>, saved: bool) -> String {
    // Align the values in the bundled serif face. A full-width row fits
    // 20 digits, but the label leaves room for only 10. Put larger values
    // on their own line instead of rounding counts or clipping digits.
    let mut summary = String::with_capacity(208);
    let mut row = |label: &str, value: String| {
        if value.len() > 10 {
            summary.push_str(label.trim_end());
            summary.push('\n');
        } else {
            summary.push_str(label);
        }
        summary.push_str(&value);
        summary.push('\n');
    };
    let activity = current.unwrap_or(Activity {
        turns: totals.turns,
        active_ms: totals.active_ms,
    });
    row("Active time   ", duration(activity.active_ms));
    row("Page turns     ", activity.turns.to_string());
    if current.is_some() {
        summary.push_str("Book avg. per session\n");
        match totals.average_session_ms() {
            Some(ms) => summary.push_str(&duration(ms)),
            None => summary.push_str("No sessions yet"),
        }
        // Devices checkpoint only cumulative book totals.
        summary.push_str(if saved {
            "\nBook totals saved"
        } else {
            "\nTotals not saved"
        });
        summary.push_str("\n↑ Book totals");
    } else {
        row("Sessions        ", totals.sessions.to_string());
        row(
            "Today            ",
            totals.today_ms.map_or_else(|| "No date".into(), duration),
        );
        row("Undated        ", duration(totals.undated_ms));
        summary.push_str(if saved {
            "Saved to disk"
        } else {
            "Not saved to disk"
        });
        summary.push_str("\n↓ This session");
    }
    summary.push_str("\nBack to reading");
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use Command::{Back, Down, Left, Right, Select, Turn, Up};
    use Panel::*;
    use sinopia_core::{Input, PixelFormat, TextReader, TextStyle, View, controls::Change};

    const FONT: &[u8] = sinopia_fonts::SERIF;
    fn chooser(row: usize) -> Panel {
        let SlotSelection::Choose(mut picker) = SlotSelection::probe(|_| true) else {
            unreachable!()
        };
        assert!(picker.focus_row(row));
        Choose(picker)
    }

    #[test]
    fn taps_target_visible_statistics_actions_and_ignore_labels_and_gutters() {
        let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let reader = TextReader::new("Reading", FONT, &frame, TextStyle::new(24)).unwrap();
        let mut tools = crate::Tools::new(None);
        let tap =
            |tools: &mut crate::Tools, x, y| tools.touch(Gesture::Tap(x, y), &reader, &frame, FONT);
        assert_eq!(tools.open(), Change::Opened);
        assert_eq!(tap(&mut tools, 0, 376), Change::None);
        assert_eq!(tap(&mut tools, 240, 376), Change::Redraw);
        assert_eq!(tools.panel, Statistics);
        assert_eq!(tap(&mut tools, 240, 256), Change::None);
        assert_eq!(tap(&mut tools, 240, 544), Change::Redraw);
        assert_eq!(tools.panel, Session);
        assert_eq!(tap(&mut tools, 240, 520), Change::Redraw);
        assert_eq!(tools.panel, Statistics);
        assert_eq!(tap(&mut tools, 240, 592), Change::Closed);
        assert_eq!(tools.open(), Change::Opened);
        assert_eq!(tap(&mut tools, 240, 472), Change::Closed);
        assert_eq!(tools.totals().turns, 0);
    }

    #[test]
    fn only_enabled_hosts_receive_one_shot_links_and_history_requests() {
        let frame = Frame::new(480, 800, 384_000).unwrap();
        let reader = TextReader::new("Page", FONT, &frame, TextStyle::new(24)).unwrap();
        for (history, row, links, back) in [
            (false, 2, true, false),
            (false, 3, false, false),
            (true, 2, true, false),
            (true, 3, false, true),
            (true, 4, false, false),
        ] {
            for touch in [false, true] {
                let mut tools = crate::Tools::new(None);
                assert_eq!(tools.open_with_links(history), Change::Opened);
                let change = if touch {
                    let n = 4 + usize::from(history);
                    let y = (0..800)
                        .find(|&y| list_row(&frame, n, 240, y) == Some(row))
                        .unwrap();
                    tools.touch(Gesture::Tap(240, y), &reader, &frame, FONT)
                } else {
                    for _ in 0..row {
                        assert_eq!(tools.command(Down, &reader, &frame, FONT), Change::Redraw);
                    }
                    tools.command(Select, &reader, &frame, FONT)
                };
                assert_eq!(
                    change,
                    if links || back {
                        Change::Redraw
                    } else {
                        Change::Closed
                    }
                );
                assert_eq!(tools.take_links_request(), links);
                assert_eq!(tools.take_return_request(), back);
                assert!(!tools.active());
                assert!(!tools.take_links_request() && !tools.take_return_request());
            }
        }
    }

    #[test]
    fn three_buttons_and_back_stay_in_the_panel() {
        let lexicon = Lexicon::new(None);
        assert_eq!(
            Menu(0, Items::Basic).next(Up, &lexicon),
            Menu(0, Items::Basic)
        );
        assert_eq!(Menu(0, Items::Basic).next(Select, &lexicon), Statistics);
        assert_eq!(Statistics.next(Up, &lexicon), Statistics);
        assert_eq!(Statistics.next(Down, &lexicon), Session);
        assert_eq!(Session.next(Down, &lexicon), Session);
        assert_eq!(Session.next(Up, &lexicon), Statistics);
        assert_eq!(Statistics.next(Select, &lexicon), Closed);
        assert_eq!(Session.next(Select, &lexicon), Closed);
        let lookup = Menu(0, Items::Basic).next(Down, &lexicon);
        assert_eq!(lookup.next(Up, &lexicon), Menu(0, Items::Basic));
        assert_eq!(lookup.next(Select, &lexicon), Loading(Load::Missing));
        assert_eq!(lookup.next(Down, &lexicon), Menu(2, Items::Basic));
        assert_eq!(
            Menu(2, Items::Basic).next(Down, &lexicon),
            Menu(2, Items::Basic)
        );
        assert_eq!(Menu(2, Items::Basic).next(Up, &lexicon), lookup);
        assert_eq!(Menu(2, Items::Basic).next(Select, &lexicon), Closed);
        for panel in [
            Menu(0, Items::Basic),
            Menu(1, Items::Basic),
            Menu(2, Items::Basic),
            Statistics,
            Session,
            chooser(0),
            Loading(Load::Slot(0)),
            Dictionary,
        ] {
            assert_eq!(panel.next(Back, &lexicon), Closed);
            for key in [
                Turn(Input::Next),
                Turn(Input::Previous),
                Left,
                Right,
                Command::Menu,
            ] {
                assert_eq!(panel.next(key, &lexicon), panel);
            }
        }
        for key in [Up, Down, Select] {
            assert_eq!(
                Loading(Load::Slot(0)).next(key, &lexicon),
                Loading(Load::Slot(0))
            );
        }
    }

    #[test]
    fn dismissal_and_validation_cancel_return_to_the_same_passage() {
        let text = include_str!("../../../examples/the-tide-clock.txt");
        for (w, h) in [(480, 800), (800, 480)] {
            let mut frame = Frame::with_format(w, h, PixelFormat::Mono1, 48_000).unwrap();
            let mut reader = TextReader::new(text, FONT, &frame, TextStyle::new(24)).unwrap();
            assert!(reader.try_turn(Input::Next).unwrap());
            let anchor = reader.position();
            let mut tools = crate::Tools::new(None);
            for (moves, exit) in [(0, Select), (1, Back), (2, Select)] {
                assert_eq!(tools.open(), Change::Opened);
                assert_eq!(tools.command(Up, &reader, &frame, FONT), Change::None);
                for _ in 0..moves {
                    assert_eq!(tools.command(Down, &reader, &frame, FONT), Change::Redraw);
                }
                if moves < 2 {
                    assert_eq!(tools.command(Select, &reader, &frame, FONT), Change::Redraw);
                }
                assert_eq!(tools.loading(), moves == 1);
                assert!(tools.draw(&reader, &mut frame, FONT).unwrap());
                assert_eq!(
                    tools.command(Turn(Input::Next), &reader, &frame, FONT),
                    Change::None
                );
                assert_eq!(tools.command(exit, &reader, &frame, FONT), Change::Closed);
                assert!(!tools.draw(&reader, &mut frame, FONT).unwrap());
                assert!(!tools.active());
                assert_eq!(reader.position(), anchor);
            }
        }
    }

    #[test]
    fn rejects_unusable_panels_and_fonts() {
        let mut small = Frame::new(100, 100, 10_000).unwrap();
        let mut panel = Frame::new(480, 800, 384_000).unwrap();
        let activity = Activity::default();
        for state in [
            Menu(0, Items::Basic),
            Statistics,
            Session,
            Loading(Load::Slot(0)),
        ] {
            assert_eq!(
                state.draw(
                    None,
                    &mut small,
                    FONT,
                    (&sample(), activity, true),
                    &Lexicon::new(None)
                ),
                Err(TextError::PageTooSmall)
            );
            assert_eq!(
                state.draw(
                    None,
                    &mut panel,
                    &[],
                    (&sample(), activity, true),
                    &Lexicon::new(None)
                ),
                Err(TextError::InvalidFont)
            );
        }
    }

    fn sample() -> Totals {
        Totals {
            active_ms: 3_723_000,
            turns: 172,
            sessions: 6,
            today_ms: None,
            undated_ms: 60_999,
        }
    }

    #[test]
    fn distinguishes_unknown_dates_short_intervals_and_unsaved_totals() {
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(125), "< 1s");
        assert_eq!(duration(59_999), "59s");
        assert_eq!(duration(60_000), "1m 00s");
        assert_eq!(duration(3_599_999), "59m 59s");
        assert_eq!(duration(3_600_000), "1h 00m");
        let mut totals = sample();
        let rows: Vec<_> = statistics(&totals, None, false)
            .lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        assert_eq!(
            rows,
            [
                "Active time 1h 02m",
                "Page turns 172",
                "Sessions 6",
                "Today No date",
                "Undated 1m 00s",
                "Not saved to disk",
                "↓ This session",
                "Back to reading"
            ]
        );
        totals.today_ms = Some(0);
        let saved = statistics(&totals, None, true);
        assert!(
            saved
                .lines()
                .any(|line| line.starts_with("Today") && line.ends_with(" 0s"))
        );
        assert!(saved.lines().any(|line| line == "Saved to disk"));
    }

    #[test]
    fn session_displays_its_own_activity_and_the_books_average() {
        let activity = Activity {
            active_ms: 1500,
            turns: 2,
        };
        let session = statistics(&sample(), Some(activity), true);
        let rows: Vec<_> = session
            .lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        assert_eq!(
            rows,
            [
                "Active time 1s",
                "Page turns 2",
                "Book avg. per session",
                "10m 20s",
                "Book totals saved",
                "↑ Book totals",
                "Back to reading"
            ]
        );
        let empty = statistics(&Totals::default(), Some(Activity::default()), false);
        assert!(empty.contains("No sessions yet\nTotals not saved"));
        let zero = statistics(
            &Totals {
                sessions: 1,
                ..Totals::default()
            },
            Some(activity),
            false,
        );
        assert!(zero.contains("Book avg. per session\n0s\n"));
    }

    fn large(value: u64) -> Totals {
        Totals {
            active_ms: value,
            turns: value,
            sessions: value,
            today_ms: Some(value),
            undated_ms: value,
        }
    }

    #[test]
    fn maximum_totals_keep_every_digit() {
        let summary = statistics(&large(u64::MAX), None, false);
        assert_eq!(summary.matches(&u64::MAX.to_string()).count(), 2);
        assert_eq!(summary.matches("5124095576030h 25m").count(), 3);
        assert_eq!(summary.lines().count(), 13);
        assert!(summary.len() <= 208);
        let current = Activity {
            active_ms: u64::MAX,
            turns: u64::MAX,
        };
        let session = statistics(
            &Totals {
                sessions: 1,
                ..large(u64::MAX)
            },
            Some(current),
            false,
        );
        assert_eq!(session.matches("5124095576030h 25m").count(), 2);
        assert!(session.contains(&u64::MAX.to_string()));
        assert_eq!(session.lines().count(), 9);
        assert!(session.len() <= 208);
    }

    // Mirror draw_list's inset and row geometry to check actual glyph bounds
    // and focus. The text must leave a clear gap before the clipping edge.
    fn check_rows(frame: &Frame, count: usize, focus: usize) {
        let unit = (frame.width().min(frame.height()) / 20).min(frame.height() / (2 * count + 5));
        let top = (frame.height() - (2 * count + 4) * unit) / 2;
        let left = frame.width() / 2 - 6 * unit;
        let right = left + 12 * unit;
        for row in 0..count {
            let bg = if focus == row { 0 } else { 255 };
            let start = top + (3 + 2 * row) * unit;
            let mut ink = false;
            for y in start..start + 2 * unit {
                assert_eq!(frame.gray_at(left - unit / 2, y), bg);
                assert_eq!(
                    frame.gray_at(right - 1, y),
                    bg,
                    "clipped row {row} of {count} at {}x{}",
                    frame.width(),
                    frame.height()
                );
                ink |= (left..right).any(|x| frame.gray_at(x, y) != bg);
            }
            assert!(ink, "empty row {row}");
        }
    }

    #[test]
    fn button_panels_fit_both_orientations_and_paperwhites() {
        for (w, h, size) in [
            (480u16, 800u16, 24),
            (800, 480, 24),
            (1236, 1648, 42),
            (1264, 1680, 44),
        ] {
            for format in [PixelFormat::Mono1, PixelFormat::Gray8] {
                let stride = if format == PixelFormat::Mono1 {
                    w.div_ceil(8)
                } else {
                    w
                };
                let budget = usize::from(stride) * usize::from(h);
                let mut frame = Frame::with_format(w, h, format, budget).unwrap();
                let reader =
                    TextReader::new("A passage to remember.", FONT, &frame, TextStyle::new(size))
                        .unwrap();
                let anchor = reader.position();
                let pixels = frame.pixels().as_ptr();
                for (panel, totals, saved, count, focus) in [
                    (Menu(0, Items::Basic), sample(), true, 3, 0),
                    (Menu(1, Items::Basic), sample(), true, 3, 1),
                    (Menu(2, Items::Basic), sample(), true, 3, 2),
                    (chooser(3), sample(), true, 4, 3),
                    (Loading(Load::Slot(0)), sample(), true, 2, 1),
                    (Statistics, sample(), false, 8, 7),
                    (Statistics, large(9_999_999_999), true, 8, 7),
                    (Statistics, large(99_999_999_999), true, 10, 9),
                    (Statistics, large(u64::MAX), false, 13, 12),
                    (Session, Totals::default(), false, 7, 6),
                    (Session, sample(), true, 7, 6),
                    (
                        Session,
                        Totals {
                            sessions: 1,
                            ..large(u64::MAX)
                        },
                        false,
                        9,
                        8,
                    ),
                ] {
                    let activity = Activity {
                        turns: totals.turns,
                        active_ms: totals.active_ms,
                    };
                    reader.render(&mut frame);
                    panel
                        .draw(
                            None,
                            &mut frame,
                            FONT,
                            (&totals, activity, saved),
                            &Lexicon::new(None),
                        )
                        .unwrap();
                    check_rows(&frame, count, focus);
                    assert_eq!(frame.pixels().as_ptr(), pixels);
                    assert_eq!(frame.pixels().len(), budget);
                    assert_eq!(reader.position(), anchor);
                }
            }
        }
    }
}
