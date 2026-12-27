//! Workers may only write a private staging file. The notebook authorizes
//! publication when polling a finished job that still belongs to this result.
use super::Panel;
use crate::notebook_export::Destination;
use std::{
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
};

pub(super) struct Job {
    dest: Destination,
    // Only the live panel holds a strong reference. Dropping a job
    // immediately removes the staging name and cancels the worker.
    done: Arc<AtomicUsize>,
    worker: JoinHandle<io::Result<usize>>,
}

impl Job {
    pub(super) fn completed(&self) -> usize {
        self.done.load(Ordering::Relaxed)
    }
}

impl Panel {
    pub(in crate::library) fn exporting(&self) -> bool {
        self.job.is_some()
    }

    pub(in crate::library) fn start_export(&mut self, path: &Path) -> io::Result<()> {
        if self.exporting() {
            return Err(io::Error::other("An export is already in progress."));
        }
        if self.searching() {
            return Err(io::Error::other("Wait for the notebook search to finish."));
        }
        if self.data.len == 0 {
            return Err(io::Error::other("No passages to export."));
        }
        let dest = Destination::new(path)?;
        let mut file = dest.writer()?;
        let rows = self.data.rows();
        let done = Arc::new(AtomicUsize::new(0));
        let progress = Arc::downgrade(&done);
        let worker = thread::Builder::new()
            .name("sinopia-notebook-export".into())
            .spawn(move || {
                let count = rows.write(&mut file, |done| {
                    progress
                        .upgrade()
                        .ok_or(io::ErrorKind::Interrupted)?
                        .store(done, Ordering::Relaxed);
                    Ok(())
                })?;
                file.sync_all()?;
                Ok(count)
            })?;
        self.job = Some(Job { dest, done, worker });
        self.search.finish();
        self.notice = Some(format!("Exporting 0 of {} · Esc to stop", self.data.len));
        Ok(())
    }

    pub(super) fn stop_export(&mut self) {
        self.job = None;
        self.notice = Some("Export cancelled".into());
    }

    pub(super) fn poll_export(&mut self) -> bool {
        let job = self.job.as_ref().unwrap();
        if !job.worker.is_finished() {
            let done = job.completed();
            self.notice = Some(format!(
                "Exporting {done} of {} · Esc to stop",
                self.data.len
            ));
            // pending_work keeps the normal 40 ms redraw timer alive.
            return false;
        }
        let Job { dest, worker, .. } = self.job.take().unwrap();
        let result = worker
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("Export worker stopped.")))
            .and_then(|n| dest.publish().map(|()| n));
        self.notice = Some(match result {
            Ok(1) => "Exported 1 passage".into(),
            Ok(n) => format!("Exported {n} passages"),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                "File changed · Export again".into()
            }
            Err(e) => format!("Export failed · {e}"),
        });
        true
    }
}
