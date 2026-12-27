//! Modal Mac profile actions. Workers own only file paths and snapshots.
//! A restore is a second, explicit action after inspecting the entire archive.
mod notes;
use super::WindowView;
use crate::{
    backup::{self, Roots, Summary},
    progress,
};
use sinopia_appkit::{Application, review::Review};
use std::{
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

fn roots() -> Option<Roots> {
    let mut roots = Roots::new(
        crate::typography::settings_dir()?,
        crate::library::state::directory()?,
    );
    roots.progress = progress::progress_dirs()?.0;
    roots.statistics = progress::statistics::Statistics::local().directory();
    roots.recovery = progress::state_dirs()?.0.join("recovery-v1");
    Some(roots)
}

fn report(s: Summary) -> String {
    let c = s.contents;
    format!(
        "{} files · {} bytes\n\nPositions and recovery    {}\nNotebook files    {}\nShared marks    {}\nHistory    {}\nLibrary    {}\nSettings    {}\n\n{} skipped during backup ({} excluded files or folders, {} links or unsafe entries).\n\nExcludes books, accounts, sync records, fonts, dictionaries, caches and local rollback folders. Keep the backup private.",
        s.files,
        s.bytes,
        c.positions,
        c.notebooks,
        c.marks,
        c.history,
        c.library,
        c.preferences,
        s.skipped,
        s.excluded,
        s.unsafe_paths
    )
}

enum Page {
    Done(&'static str, String),
    Preview(Box<backup::Plan>, PathBuf),
    Restored(Summary),
    Notes(Box<notes::Notes>),
    Recovered(notes::Scan, PathBuf),
}

impl Page {
    fn done(title: &'static str, message: String) -> Self {
        Self::Done(title, message)
    }
    fn display(&self, view: &dyn WindowView) -> Review {
        let mut page = Review {
            buttons: ["Done", "", "", "", ""],
            ..Default::default()
        };
        match self {
            Self::Done(title, message) => {
                page.title = title.to_string();
                page.text[0] = message.clone();
            }
            Self::Preview(plan, path) => {
                let s = plan.summary;
                page.title = "Review reading data".into();
                page.detail = path.display().to_string();
                page.buttons[0] = "Cancel";
                let guidance = if s.conflicts > 0 {
                    "Restore blocked. Use a clean Mac profile. Existing data will not be replaced."
                } else if s.files == s.identical {
                    "There are no new records to restore."
                } else {
                    page.buttons[4] = "Restore";
                    "Restore only a backup you trust. Existing files will be kept. Quit and reopen Sinopia after restoring."
                };
                page.text[0] = format!(
                    "{guidance}\n\n{} already present · {} conflicts\n\n{}",
                    s.identical,
                    s.conflicts,
                    report(s)
                );
            }
            Self::Restored(s) => {
                page.title = "Reading data restored".into();
                page.text[0] = format!(
                    "{} files added. {} identical files kept.\n\nReopen Sinopia to load your data. Open your library folder again if your books moved. Reinstall any custom fonts or dictionaries and sign in separately.",
                    s.files.saturating_sub(s.identical),
                    s.identical
                );
                page.buttons = ["", "", "", "", "Quit Sinopia"];
            }
            Self::Notes(n) => return n.page(view.recovery_title(n.id)),
            Self::Recovered(_, path) => {
                page.title = "Notes recovered".into();
                page.text[0] = format!(
                    "Your notebook is ready. The original files were kept here\n\n{}\n\nContinue to check the remaining books.",
                    path.display()
                );
                page.buttons[4] = "Continue";
            }
        }
        page
    }
}

struct Worker {
    task: JoinHandle<io::Result<Page>>,
    cancel: Arc<AtomicBool>,
    cancellable: bool,
}

#[derive(Default)]
pub(in crate::window) struct Panel {
    worker: Option<Worker>,
    page: Option<Page>,
}

impl Panel {
    pub fn open(&self) -> bool {
        self.page.is_some() || self.busy()
    }
    pub fn busy(&self) -> bool {
        self.worker.is_some()
    }

    fn run(
        &mut self,
        native: &Application,
        title: &'static str,
        cancellable: bool,
        work: impl FnOnce(&AtomicBool) -> io::Result<Page> + Send + 'static,
    ) {
        let busy = Review {
            title: title.into(),
            detail: "Please keep Sinopia open until this finishes.".into(),
            buttons: [if cancellable { "Cancel" } else { "" }, "", "", "", ""],
            ..Default::default()
        };
        if !native.review(&busy) {
            return;
        }
        let flag = Arc::new(AtomicBool::new(false));
        let cancel = flag.clone();
        match thread::Builder::new()
            .name("sinopia-profile".into())
            .spawn(move || work(&flag))
        {
            Ok(task) => {
                self.worker = Some(Worker {
                    task,
                    cancel,
                    cancellable,
                })
            }
            Err(error) => {
                let title = "Could not start file operation";
                native.review(&Review {
                    title: title.into(),
                    detail: error.to_string(),
                    buttons: ["Done", "", "", "", ""],
                    ..Default::default()
                });
                self.page = Some(Page::done(title, error.to_string()));
            }
        }
    }

    pub fn begin(&mut self, native: &Application, action: &str, value: String) {
        let Some(roots) = roots() else {
            native.error("The local profile folders are unavailable.");
            return;
        };
        let path = PathBuf::from(value);
        match action {
            "create-backup" => self.run(native, "Backing up reading data…", true, move |cancel| {
                let s = backup::create(&roots, &path, cancel)?;
                Ok(Page::done(
                    "Backup saved",
                    format!("{}\n\n{}", path.display(), report(s)),
                ))
            }),
            "inspect-backup" => self.run(native, "Checking backup…", true, move |cancel| {
                Ok(Page::Preview(
                    Box::new(backup::preview(&roots, &path, cancel)?),
                    path,
                ))
            }),
            "recover-notes" => self.run(native, "Checking notebooks…", true, move |cancel| {
                notes::Scan::start(roots.progress, cancel)
            }),
            _ => (),
        }
    }

    pub fn poll(&mut self, native: &Application, view: &mut dyn WindowView) {
        if !self.worker.as_ref().is_some_and(|w| w.task.is_finished()) {
            return;
        }
        let worker = self.worker.take().unwrap();
        let result = worker
            .task
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("The file worker stopped.")));
        let page = match result {
            Ok(p) => p,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                native.close_review();
                return;
            }
            Err(e) => {
                let hint = match e.kind() {
                    io::ErrorKind::StorageFull => {
                        "Check free space. For a large notebook, keep fewer entries so it fits within 4,096 local passages and 8 MiB."
                    }
                    io::ErrorKind::AlreadyExists => {
                        "Choose a new filename for a backup. Restores need a clean destination."
                    }
                    io::ErrorKind::PermissionDenied => {
                        "Check access to the source and destination folders."
                    }
                    io::ErrorKind::InvalidData => {
                        "The data may be damaged, incomplete or changed since review. Check the original files and try again."
                    }
                    _ => {
                        "Check the original files, available space and folder permissions before trying again."
                    }
                };
                Page::done("Could not finish", format!("{hint}\n\n{e}"))
            }
        };
        if matches!(page, Page::Recovered(..)) {
            view.notes_recovered();
        }
        native.review(&page.display(view));
        self.page = Some(page);
    }

    /// Returning true requests a normal quit to reload a restored profile.
    pub fn press(&mut self, native: &Application, view: &dyn WindowView, value: &str) -> bool {
        let Ok(i) = value.parse::<usize>() else {
            return false;
        };
        if let Some(worker) = &self.worker {
            if i == 0 && worker.cancellable {
                worker.cancel.store(true, Ordering::Relaxed);
                native.review(&Review {
                    title: "Cancelling…".into(),
                    ..Default::default()
                });
            }
            return false;
        }
        let Some(page) = self.page.take() else {
            return false;
        };
        match (page, i) {
            (Page::Restored(_), 4) => {
                native.close_review();
                return true;
            }
            (_, 0) => native.close_review(),
            (Page::Preview(plan, _), 4)
                if plan.summary.conflicts == 0 && plan.summary.files > plan.summary.identical =>
            {
                self.run(native, "Restoring reading data…", false, move |c| {
                    plan.apply(c).map(Page::Restored)
                });
            }
            (Page::Recovered(scan, _), 4) => {
                self.run(native, "Checking notebooks…", true, move |c| scan.next(c))
            }
            (Page::Notes(n), 1) if !n.confirming() => {
                self.run(native, "Checking notebooks…", true, move |c| {
                    n.skip().next(c)
                })
            }
            (Page::Notes(n), 4) if n.confirming() => {
                self.run(native, "Recovering notes…", false, move |_| n.apply())
            }
            (mut page, _) => {
                if let Page::Notes(n) = &mut page {
                    n.input(i);
                }
                native.review(&page.display(view));
                self.page = Some(page);
            }
        }
        false
    }
}
