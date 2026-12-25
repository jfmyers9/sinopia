//! Feed memory is released before returning the entries. For acquisitions
//! release the network before EPUB validation and atomic SD publication.
use super::{Form, Path, Reply, network};
use sinopia_esp32::{sdcard::import::Download, x4::daily::catalog::parse};
use std::io::ErrorKind;

pub(super) fn get(
    form: Box<Form>,
    path: String,
    epub: bool,
    root: &Path,
    cancel: &dyn Fn() -> bool,
    login: &dyn Fn(&str),
) -> Reply {
    let budget = network::Budget::new(cancel);
    let mut download = if epub {
        match Download::start(root) {
            Ok(file) => Some(file),
            Err(_) => return Reply::Failure(form, "Cannot write to the SD card."),
        }
    } else {
        None
    };
    let mut data = Vec::new();
    let mut failed = false;
    let response = network::catalog(&form, &path, epub, &budget, login, &mut |chunk| {
        if cancel() || failed {
            return false;
        }
        if let Some(file) = &mut download {
            failed = file.append(chunk).is_err();
        } else if chunk.len() > 65536 - data.len() || data.try_reserve(chunk.len()).is_err() {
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
        return Reply::Failure(
            form,
            if epub {
                "Check SD space and book size."
            } else {
                "Catalog too large."
            },
        );
    }
    if response.is_err() {
        let reason = match budget.stage.get() {
            network::Stage::Clock => "Could not set the clock.",
            #[cfg(feature = "x4-tailnet")]
            network::Stage::Peer | network::Stage::Tailnet(_) => "Check your Tailscale connection.",
            _ => "Check Wi-Fi, server and OPDS login.",
        };
        return Reply::Failure(form, reason);
    }
    if let Some(file) = download {
        return match file.finish(cancel) {
            Ok(_) => Reply::Imported,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Reply::Duplicate,
            Err(_) => Reply::Failure(form, "Cannot save or open this EPUB."),
        };
    }
    match parse(&data, &path) {
        Ok(entries) => Reply::Feed(form, entries),
        Err(_) => Reply::Failure(form, "Cannot read this OPDS feed."),
    }
}
