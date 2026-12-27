//! Compare exact normalized EPUB anchors. A percentage or timestamp never
//! decides which passage to keep. Validate both sides against the selected
//! publication on the worker before exposing either direction.
use super::{AtomicBool, Folder, Kind, Ordering, Path, PathBuf, io, state};
use crate::{
    library::reading,
    progress::{self, LocalProgress},
};
use sinopia_core::{BookId, ProgressStore, ReadingPosition};
use sinopia_storage::{FileProgressStore, MemoryProgressStore};

#[derive(Clone)]
pub(super) struct Book {
    pub path: PathBuf,
    pub id: BookId,
    pub local: PathBuf,
    pub previous: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Passage {
    pub at: Option<ReadingPosition>,
    pub label: String,
    pub excerpt: String,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

impl Book {
    fn store(&self) -> LocalProgress {
        LocalProgress::from_dirs(self.local.clone(), self.previous.clone())
    }

    fn passage(&self, at: Option<ReadingPosition>, cancel: &AtomicBool) -> io::Result<Passage> {
        let Some(pos) = at else {
            return Ok(Passage {
                at,
                label: "No save".into(),
                excerpt: String::new(),
            });
        };
        let mut store = MemoryProgressStore::default();
        store.save(self.id, pos).unwrap();
        let (item, _) = reading::inspect_in(
            &self.path,
            Some(self.id),
            || cancel.load(Ordering::Relaxed),
            |_| None::<()>,
            Some(&store),
        );
        let chapter = item.chapter.ok_or_else(invalid)?;
        let percent = item.percent.ok_or_else(invalid)?;
        let mut excerpt = item.location.unwrap_or_default();
        if let Some((cut, _)) = excerpt.char_indices().nth(88) {
            let end = excerpt[..cut].rfind(' ').filter(|i| *i > 0).unwrap_or(cut);
            excerpt.truncate(end);
            excerpt.push('…');
        }
        Ok(Passage {
            at,
            label: format!("Chapter {chapter} · {percent}%"),
            excerpt,
        })
    }

    fn local(&self, cancel: &AtomicBool) -> io::Result<Passage> {
        if progress::recovery_pending(&self.local, self.id) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.passage(self.store().load(self.id)?, cancel)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub desktop: Passage,
    pub reader: Passage,
    edition: String,
}

fn device_save(root: &Path, kind: Kind, id: BookId) -> io::Result<Option<ReadingPosition>> {
    let at = FileProgressStore::new(root).load_checked(id)?;
    if kind == Kind::X4 {
        // FAT staged files are never a save. Leave recovery of an
        // interrupted rotation to the card's own single writer.
        for ext in ["new", "bak"] {
            let file = root.join(format!("{id}.{ext}"));
            match file.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Ok(meta) if ext == "bak" && at.is_some() && meta.is_file() && meta.len() <= 64 =>
                {
                    #[cfg(unix)]
                    if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
                        return Err(invalid());
                    }
                }
                _ => return Err(invalid()),
            }
        }
    }
    Ok(at)
}

impl Plan {
    pub fn preview(folder: &Folder, cancel: &AtomicBool) -> io::Result<Self> {
        let book = folder.book.as_ref().ok_or_else(invalid)?;
        let edition = state::stamp(&book.path).ok_or_else(invalid)?;
        let desktop = book.local(cancel)?;
        let reader = book.passage(
            device_save(&folder.device.path, folder.kind, book.id)?,
            cancel,
        )?;
        if state::stamp(&book.path).as_ref() != Some(&edition) {
            return Err(invalid());
        }
        Ok(Self {
            desktop,
            reader,
            edition,
        })
    }

    pub fn apply(&self, folder: &Folder, import: bool, cancel: &AtomicBool) -> io::Result<()> {
        folder.check()?;
        let book = folder.book.as_ref().ok_or_else(invalid)?;
        let root = &folder.device.path;
        if self.desktop.at == self.reader.at || *self != Self::preview(folder, cancel)? {
            return Err(invalid());
        }
        folder.check()?;
        if cancel.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let mut store = book.store();
        if store.load(book.id)? != self.desktop.at
            || device_save(root, folder.kind, book.id)? != self.reader.at
            || progress::recovery_pending(&book.local, book.id)
        {
            return Err(invalid());
        }
        if import {
            let at = self.reader.at.ok_or_else(invalid)?;
            store.save_if_unchanged(book.id, self.desktop.at, at)?;
            if store.load(book.id)? != Some(at) {
                return Err(invalid());
            }
        } else {
            let at = self.desktop.at.ok_or_else(invalid)?;
            if folder.kind == Kind::X4 {
                FileProgressStore::on_fat(root).save(book.id, at)?;
            } else {
                FileProgressStore::new(root).save_if_unchanged(book.id, self.reader.at, at)?;
            }
            folder.check()?;
            if device_save(root, folder.kind, book.id)? != Some(at) {
                return Err(invalid());
            }
        }
        Ok(())
    }
}

#[cfg(feature = "networking")]
pub(super) struct Account {
    pub origin: String,
    pub service: sinopia_kosync::Service,
    pub user: String,
    pub automatic: bool,
}

#[cfg(feature = "networking")]
pub(super) fn sync(
    book: &Book,
    account: Option<Account>,
    cancel: &AtomicBool,
) -> io::Result<(Passage, Passage, &'static str)> {
    let local = book.local(cancel)?;
    let Some(account) = account else {
        return Ok((
            local,
            book.passage(None, cancel)?,
            "Sign in via K to check progress.",
        ));
    };
    if !book.path.symlink_metadata()?.is_file() {
        return Err(invalid());
    }
    let confirmed = crate::services::sync::automatic::confirmed(
        &book.local,
        &book.path,
        book.id,
        &account.origin,
        account.service,
        &account.user,
    )
    .map_err(|_| invalid())?;
    let remote = book.passage(confirmed, cancel)?;
    let status = match (local.at, remote.at) {
        (_, None) => "No confirmed passage · K to review",
        (a, b) if a == b => "Matches the last confirmation",
        (Some(_), _) if account.automatic => "Local change · recheck on open",
        _ => "Positions differ · K to review",
    };
    Ok((local, remote, status))
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn accessible_conflict_exposes_each_passage_and_only_live_choices() {
    use super::{Page, Panel, WindowView};
    use crate::{library::tests::LibraryDir, window::accessibility::Action};
    use sinopia_core::{Frame, touch::Gesture};
    let temp = LibraryDir::new();
    let mut app = temp.browser();
    let frame = Frame::new(640, 720, 640 * 720).unwrap();
    app.layout_shelf(&frame, 200);
    app.shelf.show(Some(Panel::Devices));
    let passage = |offset, excerpt: &str| Passage {
        at: Some(ReadingPosition {
            chapter: Some(0),
            byte_offset: offset,
        }),
        label: "Chapter 1 · 10%".into(),
        excerpt: excerpt.into(),
    };
    app.shelf.exchange.page = Page::Positions(Plan {
        desktop: passage(7, "Near the jetty"),
        reader: passage(9, "Behind the lighthouse"),
        edition: String::new(),
    });
    let mut pixels = vec![0; 640 * 720];
    app.paint_shelf(&mut pixels, 640, 0xffffff, 0);
    let page = app.shelf.accessible_panel(&app.catalog);
    for text in [
        "Desktop · Chapter 1 · 10% · byte 7",
        "Reader · Chapter 1 · 10% · byte 9",
        "Near the jetty",
        "Behind the lighthouse",
        "Choose the passage to keep",
        "Use reader position on Desktop",
        "Use Desktop position on reader",
    ] {
        assert!(page.items.iter().any(|item| item == text), "{text}");
    }
    assert_eq!(page.items[page.selected], "Keep both unchanged");
    let Some(Action::Tap(x, y)) = page.actions[page.selected] else {
        panic!("missing action")
    };
    app.touch(Gesture::Tap(x, y), &frame);
    assert!(matches!(app.shelf.exchange.page, Page::Home));
    app.shelf.exchange.error = Some("Reader disconnected");
    let updated = app.shelf.accessible_panel(&app.catalog);
    assert_ne!(page, updated);
    assert!(updated.items.iter().any(|s| s == "Reader disconnected"));
    assert!(
        !updated
            .items
            .iter()
            .any(|s| s.contains("Use reader position"))
    );
}
