//! One background pass, retaining only IDs and one comparison at a time.
//! Cancellation is checked between books. Apply finishes under the writer lock.
use super::{Page, Review};
use crate::notebook::{self, Choice, Entry, Recovery};
use sinopia_core::BookId;
use std::{
    io,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) struct Scan {
    root: PathBuf,
    ids: std::vec::IntoIter<BookId>,
    skipped: usize,
    unreadable: String,
    deferred: usize,
}

pub(super) struct Notes {
    scan: Scan,
    pub id: BookId,
    book: Recovery,
    index: usize,
    confirm: bool,
}

const OPTIONS: [Choice; 4] = [
    Choice::Saved,
    Choice::Pending,
    Choice::Exchanged,
    Choice::Remove,
];

impl Scan {
    pub fn start(root: PathBuf, cancel: &AtomicBool) -> io::Result<Page> {
        let ids = notebook::book_ids(&root)?.into_iter();
        Self {
            root,
            ids,
            skipped: 0,
            unreadable: String::new(),
            deferred: 0,
        }
        .next(cancel)
    }

    pub fn next(mut self, cancel: &AtomicBool) -> io::Result<Page> {
        for id in self.ids.by_ref() {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            match Recovery::review(&self.root, id) {
                Ok(None) => continue,
                Err(e) => {
                    self.skipped += 1;
                    // Limit diagnostics independently of the ID scan.
                    if self.skipped <= 32 {
                        self.unreadable.push_str(&format!("\n{id} · {}", e.kind()));
                    }
                }
                Ok(Some(book)) => {
                    return Ok(Page::Notes(Box::new(Notes {
                        scan: self,
                        id,
                        book,
                        index: 0,
                        confirm: false,
                    })));
                }
            }
        }
        let mut body = format!(
            "{} books skipped by you. {} could not be read safely.",
            self.deferred, self.skipped
        );
        if self.skipped > 0 {
            body.push_str("\n\nUnreadable book IDs");
            body.push_str(&self.unreadable);
            if self.skipped > 32 {
                body.push_str(&format!("\n…and {} others.", self.skipped - 32));
            }
            body.push_str("\n\nThe unreadable records are unchanged. Check file permissions or restore a known good backup to a clean profile.");
        }
        Ok(Page::done("No more notes to review", body))
    }
}

fn version(name: &str, entry: Option<&Entry>) -> String {
    let Some(e) = entry else {
        return format!("{name}\n\nNo readable entry");
    };
    let quote = if e.quote.is_empty() {
        &e.mark.excerpt
    } else {
        &e.quote
    };
    let state = if e.shared { "Shared" } else { "Private" };
    format!(
        "{name}\n{} · {state}\n\n{}\n\n{quote}",
        e.color.label(),
        if e.note.is_empty() {
            "No note"
        } else {
            &e.note
        }
    )
}

impl Notes {
    pub fn page(&self, title: Option<&str>) -> Review {
        let title = title
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Book {}", self.id));
        if self.confirm {
            let mut counts = [0usize; 4];
            for i in 0..self.book.len() {
                counts[self.book.row(i).unwrap().choice.index()] += 1;
            }
            let [saved, pending, exchanged, remove] = counts;
            let summary = format!(
                "Keep saved version    {saved}\nKeep interrupted version    {pending}\nKeep only the shared mark    {exchanged}\nRemove from this Mac and its exchange list    {remove}\n\n{} damaged notebook versions. Originals will be saved in a separate local folder before changes.\n\nPersonal notes and colors stay on this Mac. Passages absent from the current exchange list will be private. No connected reader is changed.",
                self.book.damaged()
            );
            return Review {
                title: "Confirm note recovery".into(),
                detail: title,
                text: [summary, String::new(), String::new()],
                buttons: ["Cancel", "", "", "Go Back", "Recover Notes"],
                ..Default::default()
            };
        }
        let row = self.book.row(self.index).unwrap();
        let m = row
            .saved
            .or(row.pending)
            .map(|e| &e.mark)
            .or(row.exchanged)
            .unwrap();
        let chapter = m
            .start
            .chapter
            .map(|i| format!("Chapter {} · ", u64::from(i) + 1))
            .unwrap_or_default();
        let end = m.end.map(|n| format!("–{n}")).unwrap_or_default();
        let label = if self.index < self.book.conflicts() {
            "Conflict"
        } else {
            "Passage"
        };
        let status = format!(
            "{label} {} of {} · {chapter}Byte {}{end} · {} conflicts · {} damaged versions\nChoose a version for each passage. Review all choices before saving.",
            self.index + 1,
            self.book.len(),
            m.start.byte_offset,
            self.book.conflicts(),
            self.book.damaged()
        );
        let exchanged = match row.exchanged {
            Some(m) => format!(
                "Current exchange\n\n{}\n\nMark only discards any private note, color and full quotation from the active notebook.",
                m.excerpt
            ),
            None => "Current exchange\n\nNo shared mark. A kept note will be private.".into(),
        };
        Review {
            title,
            detail: status,
            text: [
                version("Saved", row.saved),
                version("Interrupted", row.pending),
                exchanged,
            ],
            options: u32::from(row.saved.is_some())
                | (u32::from(row.pending.is_some()) << 1)
                | (u32::from(row.exchanged.is_some()) << 2)
                | 8,
            selected: row.choice.index(),
            buttons: [
                "Cancel",
                "Skip Book",
                if self.index > 0 { "Previous" } else { "" },
                if self.index + 1 < self.book.len() {
                    "Next"
                } else {
                    ""
                },
                "Review…",
            ],
        }
    }

    pub fn input(&mut self, index: usize) {
        match index {
            2 if !self.confirm => self.index = self.index.saturating_sub(1),
            3 if self.confirm => self.confirm = false,
            3 if self.index + 1 < self.book.len() => self.index += 1,
            4 => self.confirm = true,
            5..=8 if !self.confirm => {
                let _ = self.book.choose(self.index, OPTIONS[index - 5]);
            }
            _ => (),
        }
    }

    pub fn confirming(&self) -> bool {
        self.confirm
    }
    pub fn skip(mut self) -> Scan {
        self.scan.deferred += 1;
        self.scan
    }
    pub fn apply(self) -> io::Result<Page> {
        if !self.confirm {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let path = self.book.apply()?;
        Ok(Page::Recovered(self.scan, path))
    }
}

impl Choice {
    fn index(self) -> usize {
        match self {
            Self::Saved => 0,
            Self::Pending => 1,
            Self::Exchanged => 2,
            Self::Remove => 3,
        }
    }
}

#[test]
fn unreadable_record_is_identified_and_left_untouched() {
    let t = tempfile::tempdir().unwrap();
    let id = BookId::for_text("damaged notebook");
    let folder = t.path().join("notebook-v1");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join(format!("{id}.notes"));
    std::fs::write(&path, b"damaged").unwrap();
    let Page::Done(_, summary) = Scan::start(t.path().into(), &AtomicBool::new(false)).unwrap()
    else {
        panic!()
    };
    assert!(summary.contains(&id.to_string()));
    assert_eq!(std::fs::read(&path).unwrap(), b"damaged");
}

#[test]
fn review_after_restore_keeps_different_choices_and_archives_originals() {
    use crate::{
        backup::{self, Roots},
        notebook::{Color, Notebook},
    };
    use sinopia_core::ReadingPosition;
    use sinopia_device::annotations::{Mark, Marks};
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let flat = |name: &str| Roots::new(dir.path().join(name), dir.path().join(name));
    let src = flat("before");
    let dest = flat("after");
    let id = BookId::for_text("test");
    let mark = |n| Mark {
        start: ReadingPosition {
            chapter: None,
            byte_offset: n,
        },
        end: Some(n + 4),
        excerpt: "tide".to_string(),
    };
    let mut book = Notebook::load(&src.progress, id).unwrap();
    for n in [0, 10] {
        book.add(Entry {
            mark: mark(n),
            note: format!("saved {n}"),
            color: Color::Pink,
            shared: true,
            quote: "tide".into(),
        })
        .unwrap();
    }
    let path = src.progress.join(format!("notebook-v1/{id}.notes"));
    let saved = fs::read(&path).unwrap();
    book.update(0, "interrupted", Color::Blue, false).unwrap();
    let pending = fs::read(&path).unwrap();
    fs::write(path.with_extension("pending"), &pending).unwrap();
    fs::write(&path, &saved).unwrap();
    Marks::load(&src.progress, id)
        .unwrap()
        .replace_with([&mark(20)])
        .unwrap();
    let archive = dir.path().join("data.sinopia-backup");
    let run = AtomicBool::new(false);
    backup::create(&src, &archive, &run).unwrap();
    backup::preview(&dest, &archive, &run)
        .unwrap()
        .apply(&run)
        .unwrap();
    let Page::Notes(mut notes) = Scan::start(dest.progress.clone(), &run).unwrap() else {
        panic!("missing recovery")
    };
    let page = notes.page(Some("Tide"));
    assert!(page.text[0].contains("saved 0"));
    assert!(page.text[1].contains("interrupted"));
    assert_eq!(page.options, 11);
    notes.input(6); // interrupted note
    notes.input(3); // next
    notes.input(8); // remove second
    notes.input(4); // review
    assert!(notes.page(None).text[0].contains("exchange list    1"));
    assert!(Notebook::load(&dest.progress, id).is_err());
    notes.input(3); // return without saving
    assert_eq!(notes.page(None).selected, 3);
    notes.input(4);
    let Page::Recovered(_, originals) = notes.apply().unwrap() else {
        panic!()
    };
    assert_eq!(
        fs::read(originals.join(format!("{id}.notes"))).unwrap(),
        saved
    );
    assert_eq!(
        fs::read(originals.join(format!("{id}.pending"))).unwrap(),
        pending
    );
    let rows = Notebook::load(&dest.progress, id).unwrap().into_entries();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].note, "interrupted");
    assert_eq!(rows[0].color, Color::Blue);
    assert!(!rows[0].shared);
    assert_eq!(rows[1].mark, mark(20));
    assert!(rows[1].shared);
}
