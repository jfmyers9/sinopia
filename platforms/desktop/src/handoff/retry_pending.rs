//! Explicit shelf retries run one book at a time on the handoff worker. The
//! event loop owns only immutable catalog paths and account-scoped edit tokens.
//! A fresh open cancels remaining work. No retry can activate a restore.
use super::*;
use sinopia_core::BookId;

const MAX_EDITS: usize = 256;
const MAX_CANDIDATES: usize = 16_384;
const MAX_PATH_BYTES: usize = 16 << 20;
const CHANGED: &str = "Pending sync changed. Review again.";
const UNAVAILABLE: &str = "Cannot check pending sync.";
const BUSY: &str = "Wait for the current sync to finish.";

/// Saved snapshot of a row; an ID alone can refer to a newer edit or account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pending {
    pub book: BookId,
    pub at: ReadingPosition,
    edition: Edition,
    ledger: Ledger,
}

impl Pending {
    fn edit(&self) -> Edit {
        Edit {
            book: self.book,
            at: self.at,
            edition: self.edition,
        }
    }
}

pub(super) struct Batch {
    edits: std::vec::IntoIter<Pending>,
    current: Pending,
    candidates: Arc<Vec<(BookId, PathBuf)>>,
    account: Arc<Account>,
    dirs: ProgressDirs,
}

impl Batch {
    pub(super) fn authorized(&self, config: &SessionConfig) -> bool {
        Handoff::account(config).is_some_and(|account| {
            let a = &self.account;
            a.origin == account.origin
                && a.service == account.service
                && a.user == account.user
                && a.password == account.password
                && a.device == account.device
        })
    }

    fn job(&self) -> Job {
        let token = self.current.clone();
        let dirs = self.dirs.clone();
        let account = Arc::clone(&self.account);
        let candidates = Arc::clone(&self.candidates);
        Job::start(true, move |cancel, flag| {
            let edit = token.edit();
            let first = candidates.partition_point(|(id, _)| *id < edit.book);
            // One metadata read per candidate, up to 16,384 across the whole
            // batch. Never ask the server about an unverified sibling.
            for (_, path) in candidates[first..]
                .iter()
                .take_while(|(id, _)| *id == edit.book)
            {
                cancel.check().map_err(|_| Failure::Conflict)?;
                if !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
                    || Edition::read(path) != Ok(edit.edition)
                {
                    continue;
                }
                let mut session = retry(cancel, flag, || {
                    automatic::prepare_pending(&account, path, &dirs, edit, cancel)
                })?;
                cancel.check().map_err(|_| Failure::Conflict)?;
                session.resume_edit(edit)?;
                // resume_edit forbids any remote restore, even for a
                // freshly advanced remote with an exact passage mapping.
                session.activate()?;
                session.expect_close(edit.at);
                retry(cancel, flag, || session.finish(&account, cancel))?;
                return Ok(Work::Sent);
            }
            Ok(Work::MissingCopy)
        })
    }
}

pub(super) struct Report {
    total: usize,
    sent: usize,
    failures: Vec<(BookId, &'static str)>,
    cancelled: bool,
}

impl Handoff {
    /// Read-only redraw path. Never opens the ledger or an EPUB.
    pub(crate) fn pending_edit(&self, book: BookId) -> Option<Pending> {
        let e = self.queue.edits.iter().find(|e| e.book == book)?;
        Some(Pending {
            book,
            at: e.at,
            edition: e.edition,
            ledger: self.queue.ledger.clone()?,
        })
    }

    pub(crate) fn retry_reason(&self, book: BookId) -> Option<&'static str> {
        self.report
            .as_ref()?
            .failures
            .iter()
            .find_map(|&(id, msg)| (id == book).then_some(msg))
    }

    pub(crate) fn retrying_pending(&self) -> bool {
        self.batch.is_some()
    }

    pub(crate) fn cancel_retry(&mut self) {
        if self.retrying_pending()
            && let Some(job) = &self.job
        {
            job.cancel.cancel();
        }
    }

    pub(crate) fn retry_status(&self) -> Option<String> {
        let report = self.report.as_ref()?;
        let done = report.sent + report.failures.len();
        Some(if self.retrying_pending() {
            format!(
                "Retrying {} of {} · {} synced",
                done + 1,
                report.total,
                report.sent
            )
        } else if report.cancelled {
            format!("Stopped · {} of {} synced", report.sent, report.total)
        } else {
            format!(
                "{} synced · {} pending",
                report.sent,
                report.total - report.sent
            )
        })
    }

    fn check_pending(
        &self,
        config: &SessionConfig,
        dirs: Option<&ProgressDirs>,
        edits: &[Pending],
    ) -> Result<Account, &'static str> {
        if self.pending() || self.active.is_some() || self.opening.is_some() || self.queue.waiting()
        {
            return Err(BUSY);
        }
        let account = Self::account(config).ok_or("Enable automatic sync and sign in.")?;
        let ledger = Ledger::for_account(&dirs.ok_or(UNAVAILABLE)?.current, &account)
            .map_err(|_| UNAVAILABLE)?;
        let current = ledger.read().map_err(|_| UNAVAILABLE)?;
        if Some(&ledger) != self.queue.ledger.as_ref()
            || edits
                .iter()
                .any(|token| token.ledger != ledger || !current.contains(&token.edit()))
        {
            return Err(CHANGED);
        }
        Ok(account)
    }

    pub(crate) fn forget_pending(
        &mut self,
        config: &SessionConfig,
        dirs: Option<&ProgressDirs>,
        edit: &Pending,
    ) -> Result<(), &'static str> {
        self.check_pending(config, dirs, std::slice::from_ref(edit))?;
        edit.ledger
            .forget(edit.edit())
            .map_err(|_| "Cannot forget this edit. Review again.")?;
        self.queue.reload();
        self.report = None;
        self.status = None;
        Ok(())
    }

    pub(crate) fn retry_pending(
        &mut self,
        config: &SessionConfig,
        dirs: Option<&ProgressDirs>,
        edits: Vec<Pending>,
        mut candidates: Vec<(BookId, PathBuf)>,
    ) -> Result<(), &'static str> {
        if edits.is_empty()
            || edits.len() > MAX_EDITS
            || edits
                .iter()
                .enumerate()
                .any(|(i, e)| edits[..i].iter().any(|other| other.book == e.book))
        {
            return Err(CHANGED);
        }
        let mut remaining = MAX_PATH_BYTES;
        if candidates.len() > MAX_CANDIDATES
            || candidates.iter().any(|(_, p)| {
                let len = p.as_os_str().len();
                if len > 8192 || len > remaining {
                    return true;
                }
                remaining -= len;
                false
            })
        {
            return Err("Too many paths. Retry one book.");
        }
        let account = self.check_pending(config, dirs, &edits)?;
        let total = edits.len();
        let mut failures = Vec::new();
        failures.try_reserve_exact(total).map_err(|_| UNAVAILABLE)?;
        candidates.sort_unstable_by_key(|(id, _)| *id);
        let mut edits = edits.into_iter();
        let batch = Batch {
            current: edits.next().ok_or(CHANGED)?,
            edits,
            candidates: Arc::new(candidates),
            account: Arc::new(account),
            dirs: dirs.ok_or(UNAVAILABLE)?.clone(),
        };
        self.job = Some(batch.job());
        self.batch = Some(batch);
        self.report = Some(Report {
            sent: 0,
            total,
            failures,
            cancelled: false,
        });
        self.status = Some(Status::Sending);
        Ok(())
    }

    pub(super) fn finish_retry(&mut self, result: Result<Work, Failure>, cancelled: bool) {
        let Some(mut batch) = self.batch.take() else {
            return;
        };
        let Some(report) = self.report.as_mut() else {
            return;
        };
        if cancelled {
            report.cancelled = true;
            self.status = None;
            return;
        }
        let token = &batch.current;
        let reason = match result {
            Ok(Work::Sent) if token.ledger.confirm(token.edit()).is_ok() => None,
            Ok(Work::Sent) => Some("Check pending sync"),
            Ok(Work::MissingCopy) => Some("Locate original EPUB"),
            Ok(Work::Open(_)) | Err(Failure::Conflict) => Some("Review progress"),
            Err(Failure::Offline) => Some("Offline"),
            Err(Failure::Credentials) => Some("Sign in again"),
            Err(Failure::Unavailable) => Some("Check book and save"),
        };
        self.queue.reload();
        if let Some(reason) = reason {
            report.failures.push((token.book, reason));
            // Every item uses the same server and credentials. Stop after
            // authentication fails or the connection retry is exhausted.
            if matches!(result, Err(Failure::Credentials | Failure::Offline)) {
                report
                    .failures
                    .extend(batch.edits.by_ref().map(|edit| (edit.book, reason)));
            }
        } else {
            report.sent += 1;
        }
        if let Some(next) = batch.edits.next() {
            batch.current = next;
            self.job = Some(batch.job());
            self.batch = Some(batch);
            self.status = Some(Status::Sending);
        } else {
            self.status = if report.failures.is_empty() {
                Some(Status::Sent)
            } else {
                Some(Status::NeedsReview)
            };
        }
    }
}
