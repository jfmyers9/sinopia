//! Feed memory is released before returning the entries. For acquisitions
//! release the network before EPUB validation and atomic SD publication.
use super::{Form, Path, Reply, TransportError, network};
use sinopia_esp32::{
    sdcard::import::{Acquisition, Download},
    x4::daily::catalog::{MAX_FEED_BYTES, parse},
};
use std::io::{self, ErrorKind};

#[cfg(test)]
mod tests;

const BATCH: usize = 4096;

#[derive(Debug, PartialEq)]
enum Failure {
    Stopped,
    Storage,
    Network,
}

// Full batches go to the staging file as they arrive. Only flush the
// partial tail after framing and transport teardown have both succeeded.
// There is deliberately no flush on drop, including after a failed write.
fn stage(
    cancel: &dyn Fn() -> bool,
    receive: impl FnOnce(&mut dyn FnMut(&[u8]) -> bool) -> Result<(), TransportError>,
    mut append: impl FnMut(&[u8]) -> io::Result<()>,
) -> Result<(), Failure> {
    let check = || {
        if cancel() {
            Err(Failure::Stopped)
        } else {
            Ok(())
        }
    };
    check()?;
    let mut pending = Vec::new();
    pending
        .try_reserve_exact(BATCH)
        .map_err(|_| Failure::Storage)?;
    let mut remaining = Download::MAX_BYTES;
    let mut flush = |bytes: &[u8]| {
        check()?;
        append(bytes).map_err(|_| Failure::Storage)?;
        check()
    };
    let mut push = |mut chunk: &[u8]| {
        check()?;
        remaining = remaining.checked_sub(chunk.len()).ok_or(Failure::Storage)?;
        while !chunk.is_empty() {
            let n = chunk.len().min(BATCH - pending.len());
            pending.extend_from_slice(&chunk[..n]);
            chunk = &chunk[n..];
            if pending.len() == BATCH {
                flush(&pending)?;
                pending.clear();
            }
        }
        Ok(())
    };
    let mut status = Ok(());
    let response = receive(&mut |chunk| {
        if status.is_ok() {
            status = push(chunk);
        }
        status.is_ok()
    });
    status?;
    check()?;
    response.map_err(|error| match error {
        TransportError::Cancelled => Failure::Stopped,
        _ => Failure::Network,
    })?;
    if !pending.is_empty() {
        flush(&pending)?;
    }
    Ok(())
}

pub(super) fn get(
    form: Box<Form>,
    path: String,
    epub: bool,
    root: &Path,
    cancel: &dyn Fn() -> bool,
    login: &dyn Fn(&str),
) -> Reply {
    if cancel() {
        return Reply::Stopped;
    }
    let budget = network::Budget::new(cancel);
    let fetch = |sink: &mut dyn FnMut(&[u8]) -> bool| {
        network::catalog(&form, &path, epub, &budget, login, sink)
    };
    let reason = || match budget.stage.get() {
        network::Stage::Clock => "Could not set the clock.",
        #[cfg(feature = "x4-tailnet")]
        network::Stage::Peer | network::Stage::Tailnet(_) => "Check your Tailscale connection.",
        _ => "Check Wi-Fi, server and OPDS login.",
    };
    if epub {
        let Ok(mut file) = Download::start(root) else {
            return Reply::Failure(form, "Cannot write to the SD card.");
        };
        let result = stage(cancel, fetch, |bytes| file.append(bytes));
        if cancel() {
            return Reply::Stopped;
        }
        let key = Acquisition::new(&form, &path);
        return match result {
            Err(Failure::Stopped) => Reply::Stopped,
            Err(Failure::Storage) => Reply::Failure(form, "Check SD space and book size."),
            Err(Failure::Network) => Reply::Failure(form, reason()),
            Ok(()) => match file.finish_catalog(key, cancel) {
                Ok(_) => Reply::Imported,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => Reply::Duplicate,
                Err(_) if cancel() => Reply::Stopped,
                Err(_) => Reply::Failure(form, "Cannot save or open this EPUB."),
            },
        };
    }

    let mut data = Vec::new();
    let mut failed = false;
    let response = fetch(&mut |chunk| {
        if cancel() || failed {
            return false;
        }
        if chunk.len() > MAX_FEED_BYTES - data.len() || data.try_reserve(chunk.len()).is_err() {
            failed = true;
        } else {
            data.extend_from_slice(chunk);
        }
        !failed
    });
    if cancel() {
        return Reply::Stopped;
    }
    if failed {
        return Reply::Failure(form, "Catalog too large.");
    }
    if response.is_err() {
        return Reply::Failure(form, reason());
    }
    match parse(&data, &path) {
        Ok(entries) => Reply::Feed(form, entries),
        Err(_) => Reply::Failure(form, "Cannot read this OPDS feed."),
    }
}
