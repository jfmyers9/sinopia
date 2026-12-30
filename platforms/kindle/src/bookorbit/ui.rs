//! Generate tap targets and paint from the same logical geometry.
use super::*;
const LABELS: [&str; 5] = [
    "HTTPS server",
    "Sync username",
    "Sync password",
    "OPDS username",
    "OPDS password",
];
const LOWER: [&str; 5] = [
    "1234567890",
    "qwertyuiop",
    "asdfghjkl-",
    "zxcvbnm._@",
    "!#$%&*+/:?",
];
const UPPER: [&str; 5] = [
    "~^`=|\\;,'\"",
    "QWERTYUIOP",
    "ASDFGHJKL-",
    "ZXCVBNM._@",
    "()[]{}<>!?",
];

pub(super) enum Action {
    Back,
    Account,
    Field(usize),
    Key(char),
    Delete,
    Clear,
    Shift,
    Done,
    Remember,
    Forget,
    Test,
    Check,
    Catalog,
    Next,
    Previous,
    Entry(usize),
    Download(usize),
    Choose(bool),
    Accept,
}

fn shown(i: usize, s: &str) -> String {
    if s.is_empty() {
        "Tap to enter".into()
    } else if matches!(i, 2 | 4) {
        "••••••••".into()
    } else {
        s.into()
    }
}

impl Orbit {
    pub(super) fn controls(&self) -> Vec<(Rect, String, Action)> {
        use Action::*;
        let mut rows = vec![(
            Rect(901, 52, 231, 100),
            if matches!(self.page, Page::Waiting) {
                "Cancel"
            } else {
                "Back"
            }
            .into(),
            Back,
        )];
        let button = |y, label: &str, action| (Rect(75, y, 1050, 120), label.to_owned(), action);
        match &self.page {
            Page::Home => {
                if self.path.is_some() {
                    rows.push(button(510, "Check reading progress", Check));
                } else {
                    rows.push(button(510, "Browse catalog", Catalog));
                }
                rows.push(button(670, "Server and accounts", Account));
                rows.push(button(830, "Test sync login", Test));
            }
            Page::Account => {
                for (i, label) in LABELS.iter().enumerate() {
                    rows.push(button(
                        284 + i * 151,
                        &format!("{label}    {}", shown(i, &self.fields[i])),
                        Field(i),
                    ));
                }
                if self.private.is_some() {
                    rows.push(button(1150, "Remember on this Kindle", Remember));
                }
                rows.push(button(1320, "Forget accounts", Forget));
            }
            Page::Edit(_, _, upper) => {
                for (j, row) in if *upper { UPPER } else { LOWER }.iter().enumerate() {
                    for (i, k) in row.chars().enumerate() {
                        rows.push((
                            Rect(46 + i * 112, 590 + j * 125, 101, 113),
                            k.to_string(),
                            Key(k),
                        ));
                    }
                }
                for (i, (label, action)) in [
                    ("Shift", Shift),
                    ("Space", Key(' ')),
                    ("Delete", Delete),
                    ("Clear", Clear),
                ]
                .into_iter()
                .enumerate()
                {
                    rows.push((Rect(46 + i * 280, 1220, 267, 115), label.into(), action));
                }
                rows.push(button(1380, "Done", Done));
            }
            Page::Feed => {
                let page = self.feed_page();
                for i in page.start..(page.start + ROWS).min(self.entries.len()) {
                    rows.push((
                        Rect(70, 288 + (i - page.start) * 172, 1060, 172),
                        String::new(),
                        Entry(i),
                    ));
                }
                if page.previous().is_some() {
                    rows.push((Rect(75, 1360, 350, 120), "Previous".into(), Previous));
                }
                if page.next().is_some() {
                    rows.push((Rect(775, 1360, 350, 120), "Next".into(), Next));
                }
            }
            // A repeated tap on a row or sync choice must never authorize a write.
            Page::Download(i) => rows.push(button(1370, "Download to library", Download(*i))),
            Page::Review(p) => {
                if p.server_position().is_some() {
                    rows.push(button(1030, "Use BookOrbit position", Choose(false)));
                }
                rows.push(button(1190, "Set BookOrbit to this page", Choose(true)));
            }
            Page::Confirm(_, upload) => rows.push(button(
                1370,
                if *upload {
                    "Update BookOrbit now"
                } else {
                    "Go to this passage"
                },
                Accept,
            )),
            _ => {}
        }
        rows
    }

    pub fn draw(&self, frame: &mut Frame, serif: &[u8]) -> Result<(), TextError> {
        frame.clear();
        let mut c = Canvas::new(frame, serif)?;
        c.title(67, "BookOrbit", 70..868, 104, false);
        c.fill(Rect(70, 192, 1060, 4), 0);
        match &self.page {
            Page::Home => {
                c.label(33, "TAILSCALE   /   HTTPS", 75..1125, 290, false);
                c.title(
                    47,
                    if self.fields[0].is_empty() {
                        "Set up your server to get started"
                    } else {
                        &self.fields[0]
                    },
                    75..1125,
                    388,
                    false,
                );
                c.fill(Rect(75, 1030, 1050, 2), 0);
                for (y, label, ready) in [
                    (1110, "Reading progress", self.sync_ready()),
                    (
                        1210,
                        "Catalog",
                        network::origin(&self.fields[0]).is_some()
                            && sinopia_reader::opds::valid_basic_credentials(
                                &self.fields[3],
                                &self.fields[4],
                            ),
                    ),
                ] {
                    c.title(40, label, 75..600, y, false);
                    c.label(
                        32,
                        if ready {
                            "Account entered"
                        } else {
                            "Setup needed"
                        },
                        645..1125,
                        y,
                        true,
                    );
                }
                c.label(
                    31,
                    "Enable Wi-Fi and Tailscale before connecting.",
                    75..1125,
                    1370,
                    false,
                );
                if self.path.is_some() {
                    c.label(
                        31,
                        "Hold the lower right corner to check progress.",
                        75..1125,
                        1440,
                        false,
                    );
                }
            }
            Page::Account => {
                c.label(
                    30,
                    "Enter the server first. Changing it clears both passwords.",
                    75..1125,
                    233,
                    false,
                );
                c.label(
                    30,
                    if self.private.is_some() {
                        "Remember saves passwords as plain text in private storage."
                    } else {
                        "Accounts last until exit."
                    },
                    75..1125,
                    1090,
                    false,
                );
            }
            Page::Edit(i, value, _) => {
                c.title(48, LABELS[*i], 75..1125, 290, false);
                let text = if matches!(i, 2 | 4) {
                    format!(
                        "{}   ({} characters)",
                        "•".repeat(value.len().min(12)),
                        value.len()
                    )
                } else {
                    value
                        .chars()
                        .rev()
                        .take(35)
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect()
                };
                c.label(36, &text, 75..1125, 399, false);
                c.label(
                    30,
                    if *i == 0 {
                        "machine.tailnet.ts.net    or    machine.tailnet.ts.net:8443"
                    } else {
                        "Done applies this field for the current session."
                    },
                    75..1125,
                    501,
                    false,
                );
            }
            Page::Waiting => c.lines(
                43,
                if self
                    .job
                    .as_ref()
                    .is_some_and(|j| j.cancel.load(Ordering::Acquire))
                {
                    "Cancelling transfer…"
                } else {
                    "Connecting through Tailscale…"
                },
                75..1125,
                540,
            ),
            Page::Status(message) => c.lines(42, message, 75..1125, 535),
            Page::Feed => {
                let page = self.feed_page();
                c.label(32, "CATALOG", 75..375, 245, false);
                if self.entries.is_empty() {
                    c.title(50, "Empty catalog", 75..1125, 665, true);
                } else {
                    c.label(
                        32,
                        &format!(
                            "{}–{} of {}",
                            page.start + 1,
                            (page.start + ROWS).min(self.entries.len()),
                            self.entries.len()
                        ),
                        820..1125,
                        245,
                        true,
                    );
                    c.fill(Rect(70, 1320, 1060, 3), 0);
                    c.label(
                        36,
                        &format!("{}  /  {}", page.number, page.pages),
                        430..770,
                        1420,
                        true,
                    );
                }
            }
            Page::Download(i) => {
                let item = &self.entries[*i];
                c.cover(None, Rect(466, 297, 268, 400), &item.title);
                c.lines(53, &item.title, 75..1125, 850);
                c.label(37, &item.author, 75..1125, 979, false);
                c.label(33, "EPUB    ·    Up to 32 MiB", 75..1125, 1120, false);
            }
            Page::Review(p) | Page::Confirm(p, _) => {
                let (here, there) = p.passages();
                let heading = match p.comparison() {
                    Comparison::Ahead => "BookOrbit is ahead",
                    Comparison::Behind => "This Kindle is ahead",
                    _ => "No BookOrbit position yet",
                };
                c.title(49, heading, 75..1125, 290, false);
                c.fill(Rect(75, 369, 1050, 2), 0);
                c.fill(Rect(75, 646, 1050, 2), 0);
                c.fill(Rect(75, 931, 1050, 2), 0);
                for (y, label, position) in [
                    (440, "ON THIS KINDLE", Some(p.reader_position())),
                    (713, "ON BOOKORBIT", p.server_position()),
                ] {
                    c.label(32, label, 75..690, y, false);
                    if let Some(chapter) = position.and_then(|pos| pos.chapter) {
                        c.label(31, &format!("Chapter {}", chapter + 1), 742..1125, y, true);
                    }
                }
                c.lines(39, here, 75..1125, 554);

                c.lines(39, there.unwrap_or("No saved passage"), 75..1125, 828);
                if let Page::Confirm(_, publish) = &self.page {
                    c.lines(
                        36,
                        if *publish {
                            "Replace the server position using the Kindle clock?"
                        } else {
                            "Move this Kindle to the server passage?"
                        },
                        75..1125,
                        1030,
                    );
                }
            }
            Page::Closed => {}
        }
        for (r, label, action) in self.controls() {
            if let Action::Entry(i) = action {
                let item = &self.entries[i];
                let y = r.1 + r.3 / 2;
                c.fill(Rect(70, r.1, 1060, 2), 165);
                if item.epub {
                    c.cover(None, Rect(79, y - 68, 90, 132), &item.title);
                    let title_y = if item.author.is_empty() { y } else { y - 24 };
                    c.lines(41, &item.title, 207..978, title_y);
                    c.label(31, &item.author, 207..978, y + 47, false);
                    c.label(30, "EPUB", 982..1125, y, true);
                } else {
                    c.outline(Rect(83, y - 19, 82, 54), 4);
                    c.outline(Rect(83, y - 32, 36, 17), 4);
                    c.lines(44, &item.title, 207..994, y);
                    c.line((1058, y - 23), (1081, y), 5);
                    c.line((1081, y), (1058, y + 23), 5);
                }
                continue;
            }
            c.button(
                r,
                &label,
                matches!(
                    action,
                    Action::Done
                        | Action::Accept
                        | Action::Download(_)
                        | Action::Catalog
                        | Action::Check
                ),
            );
        }
        Ok(())
    }
}
