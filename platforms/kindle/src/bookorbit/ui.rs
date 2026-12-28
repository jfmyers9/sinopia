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
                for (n, item) in self.entries.iter().skip(self.offset).take(7).enumerate() {
                    rows.push(button(
                        279 + n * 146,
                        &format!(
                            "{}   {}",
                            if item.epub { "EPUB" } else { "Open" },
                            item.title
                        ),
                        Entry(self.offset + n),
                    ));
                }
                if self.offset > 0 {
                    rows.push((Rect(75, 1360, 500, 120), "Previous".into(), Previous));
                }
                if self.offset + 7 < self.entries.len() {
                    rows.push((Rect(625, 1360, 500, 120), "Next".into(), Next));
                }
            }
            Page::Download(i) => rows.push(button(840, "Download to library", Download(*i))),
            Page::Review(p) => {
                if p.server_position().is_some() {
                    rows.push(button(1030, "Use BookOrbit position", Choose(false)));
                }
                rows.push(button(1190, "Set BookOrbit to this page", Choose(true)));
            }
            Page::Confirm(_, upload) => rows.push(button(
                1170,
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

    pub fn draw(&self, frame: &mut Frame) -> Result<(), TextError> {
        frame.clear();
        let mut c = Canvas::new(frame, SANS)?;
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
                c.label(
                    34,
                    "You choose when to connect and what to change.",
                    75..1125,
                    1100,
                    false,
                );
                c.label(
                    32,
                    "Enable Wi-Fi and Tailscale before connecting.",
                    75..1125,
                    1180,
                    false,
                );
                if self.path.is_some() {
                    c.label(
                        32,
                        "Hold the lower right corner to check progress.",
                        75..1125,
                        1260,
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
            Page::Feed => c.label(
                32,
                &format!("Catalog    ·    {} entries", self.entries.len()),
                75..1125,
                230,
                false,
            ),
            Page::Download(i) => {
                let item = &self.entries[*i];
                c.lines(50, &item.title, 75..1125, 399);
                c.label(37, &item.author, 75..1125, 552, false);
                c.label(33, "EPUB    ·    Up to 32 MiB", 75..1125, 679, false);
            }
            Page::Review(p) | Page::Confirm(p, _) => {
                let (here, there) = p.passages();
                let heading = match p.comparison() {
                    Comparison::Ahead => "BookOrbit is ahead",
                    Comparison::Behind => "This Kindle is ahead",
                    _ => "No BookOrbit position yet",
                };
                c.title(49, heading, 75..1125, 290, false);
                c.label(32, "ON THIS KINDLE", 75..1125, 440, false);
                c.lines(39, here, 75..1125, 554);
                c.label(32, "ON BOOKORBIT", 75..1125, 713, false);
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
            c.button(
                r,
                &label,
                matches!(action, Action::Done | Action::Accept | Action::Download(_)),
            );
        }
        Ok(())
    }
}
