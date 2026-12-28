//! A detached review keeps the exact snapshot and the original destination.
//! No open book, protocol client or network resources survive the job.
use super::{
    BookId, Channel, Error, Form, Http, Outcome, Path, ReadingPosition, Report, Sender, Transfer,
    classify, network,
};
use sinopia_kosync::{
    Client, Comparison, FileSource,
    manual::{self, Anchor, Confirmation, Pending, ReviewError, TransferError},
};
use std::{
    cell::RefCell,
    fs::File,
    hash::{DefaultHasher, Hasher},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) struct Offer {
    form: Box<Form>,
    pending: Pending,
    path: PathBuf,
    anchor: Anchor,
    device_id: String,
    #[cfg(feature = "x4-tailnet")]
    resolved: Option<String>,
}

// Stable public label for this reader. Never put a raw station address,
// local path, account name or secret in the progress record.
fn label(device: [u8; 6]) -> String {
    let mut hash = DefaultHasher::new();
    hash.write(b"sinopia-x4-pro");
    hash.write(&device);
    format!("x4-{:016x}", hash.finish())
}

impl Channel<'_> {
    fn client<'a>(
        &'a self,
        form: &'a Form,
        device_id: &str,
        publish: bool,
        operation: &'a mut dyn Sender,
        stats: bool,
    ) -> Result<Client<Http<'a>>, Outcome> {
        let (_, _, _, user, key) = form.fields();
        let mut sender = Http::new(self, form, publish);
        sender.operation = Some(operation);
        sender.stats = stats;
        let service = sender.service;
        Client::loopback(sender, 1, service, user, key, "Sinopia X4 Pro", device_id)
            .map_err(|error| self.failure(error))
    }

    fn upload_time(
        &self,
        client: &mut Client<Http<'_>>,
        document: &sinopia_kosync::Document,
        root: &Path,
        book: BookId,
    ) -> Result<(), Error> {
        use sinopia_esp32::x4::time_log::Batch;
        use sinopia_kosync::{MAX_PAGE_EVENTS, PageEvent};

        // Bound one check even with years of offline reading. Each request
        // shares the original deadline and needs its own complete receipt.
        for _ in 0..4 {
            if self.cancelled() {
                break;
            }
            let Some(batch) =
                Batch::load(root, book, MAX_PAGE_EVENTS).map_err(|_| Error::InvalidLocal)?
            else {
                break;
            };
            let mut events = Vec::new();
            events
                .try_reserve_exact(batch.events().len())
                .map_err(|_| Error::TooLarge)?;
            events.extend(batch.events().iter().map(|e| PageEvent {
                start_time: e.start,
                duration_seconds: e.seconds,
                page: e.permille,
                total_pages: 1000,
            }));
            if self.cancelled() {
                break;
            }
            client.upload_page_stats(document, &events)?;
            if self.cancelled() {
                break;
            }
            let more = batch.more();
            batch.acknowledge().map_err(|_| Error::InvalidLocal)?;
            println!("X4 reading time acknowledged");
            if !more {
                break;
            }
        }
        Ok(())
    }

    pub(super) fn review(
        &self,
        form: Box<Form>,
        root: &Path,
        path: PathBuf,
        book: BookId,
        position: ReadingPosition,
        device: [u8; 6],
    ) -> Report {
        let anchor = Anchor {
            book,
            position,
            modified: 0,
        };
        let device_id = label(device);
        let inspect = || {
            let file = File::open(&path).map_err(|_| Outcome::NoBook)?;
            let source = FileSource(RefCell::new(file));
            let cancel = || self.cancelled();
            let budget = network::Budget::new(&cancel);
            let (ssid, password, origin, _, _) = form.fields();
            #[cfg(feature = "x4-tailnet")]
            let approval = |link: &str| self.approval.publish(link);
            #[cfg(not(feature = "x4-tailnet"))]
            if form.uses_tailnet() {
                return Err(Outcome::Unavailable);
            }
            let result = network::with_operation(
                ssid,
                password,
                origin,
                &budget,
                #[cfg(feature = "x4-tailnet")]
                form.uses_tailnet().then_some(&approval as &dyn Fn(&str)),
                |operation| {
                    let mut client =
                        self.client(&form, &device_id, false, operation, form.bookorbit())?;
                    let result = client
                        .manual_at_with_history(&source, anchor, cancel, |client, document| {
                            if self.upload_time(client, document, root, book).is_err() {
                                println!("X4 reading time pending");
                            }
                        })
                        .map(|review| review.detach());
                    #[cfg(feature = "x4-tailnet")]
                    if !operation.resolved.is_empty() {
                        self.resolved
                            .set(Some(std::mem::take(&mut operation.resolved)));
                    }
                    Ok(result)
                },
            );
            self.stage.set(budget.stage.get());
            result
                .map_err(|error| self.failure(Error::Transport(error)))??
                .map_err(|error| match error {
                    ReviewError::LocalUnmapped => Outcome::LocalUnmapped,
                    ReviewError::MissingPointer => Outcome::MissingPointer,
                    ReviewError::RemoteUnmapped => Outcome::Unmapped,
                    ReviewError::Other(error) => self.failure(error),
                })
        };
        let pending = match inspect() {
            Ok(pending) => pending,
            Err(outcome) => {
                // Log only fixed reason codes, never the request, EPUB, pointer
                // or remote record. No detached review exists on these paths.
                let reason = match outcome {
                    Outcome::LocalUnmapped => "local-unmapped",
                    Outcome::MissingPointer => "server-pointer-missing",
                    Outcome::Unmapped => "server-pointer-unmapped",
                    Outcome::TailnetTimeout => "tailnet-timeout",
                    Outcome::Tunnel => "tailnet-route",
                    Outcome::Timeout => "timeout",
                    _ => "failed",
                };
                println!("X4 sync review reason={reason}");
                return Report::Checked(outcome, form);
            }
        };
        match pending.comparison() {
            Comparison::Ahead | Comparison::Behind | Comparison::Missing => {
                if pending.comparison() == Comparison::Missing {
                    println!("X4 sync review reason=server-record-missing");
                }
                Report::Offered(Box::new(Offer {
                    form,
                    pending,
                    path,
                    anchor,
                    device_id,
                    #[cfg(feature = "x4-tailnet")]
                    resolved: self.resolved.take(),
                }))
            }
            other => Report::Checked(classify(other), form),
        }
    }
}

impl Offer {
    pub(super) fn server_position(&self) -> Option<ReadingPosition> {
        self.pending.server_position()
    }

    pub(super) fn passages(&self) -> (&str, Option<&str>) {
        self.pending.passages()
    }

    pub(super) fn outcome(&self) -> Outcome {
        classify(self.pending.comparison())
    }

    pub(super) fn upload(&self) -> Transfer {
        if self.form.bookorbit() {
            Transfer::SetNow
        } else {
            Transfer::Publish
        }
    }

    pub(super) fn validate(
        &self,
        action: Transfer,
        path: &Path,
        book: BookId,
        position: ReadingPosition,
    ) -> Result<Confirmation, Outcome> {
        if path != self.path || self.anchor.book != book || self.anchor.position != position {
            return Err(Outcome::Changed);
        }
        match action {
            Transfer::Restore if self.pending.comparison() != Comparison::Missing => {
                Ok(Confirmation::Restore)
            }
            Transfer::Publish if !self.form.bookorbit() => Ok(Confirmation::Publish),
            // The review GET already required a valid network/RTC clock.
            // Match the firmware's UTC bounds at the explicit user action.
            Transfer::SetNow if self.form.bookorbit() => set_now(SystemTime::now()),
            _ => Err(Outcome::Changed),
        }
    }

    pub(super) fn confirm(self, channel: &Channel<'_>, confirmation: Confirmation) -> Outcome {
        let Ok(file) = File::open(&self.path) else {
            return Outcome::Changed;
        };
        let publish = !matches!(confirmation, Confirmation::Restore);
        let cancel = || channel.cancelled();
        let budget = network::Budget::new(&cancel);
        let (ssid, password, origin, _, _) = self.form.fields();
        // The detached form owns the direct origin. A private review must
        // also retain its fully expanded HTTPS name. Never try another route.
        #[cfg(feature = "x4-tailnet")]
        let approval = |link: &str| channel.approval.publish(link);
        #[cfg(feature = "x4-tailnet")]
        let (origin, login) = match (self.form.uses_tailnet(), self.resolved.as_deref()) {
            (true, Some(resolved)) => (resolved, Some(&approval as &dyn Fn(&str))),
            (false, None) => (origin, None),
            _ => return Outcome::Changed,
        };
        #[cfg(not(feature = "x4-tailnet"))]
        if self.form.uses_tailnet() {
            return Outcome::Changed;
        }
        let mut attempted = false;
        let transfer = network::with_operation(
            ssid,
            password,
            origin,
            &budget,
            #[cfg(feature = "x4-tailnet")]
            login,
            |operation| {
                let mut client =
                    channel.client(&self.form, &self.device_id, publish, operation, false)?;
                // The daily overlay serializes local changes through the join.
                // The first send follows all local and request preflight checks.
                let result = self.pending.confirm(
                    &mut client,
                    confirmation,
                    &FileSource(RefCell::new(file)),
                    || Some(self.anchor),
                    cancel,
                );
                attempted = matches!(
                    result,
                    Ok(manual::Outcome::Published { .. } | manual::Outcome::Unchanged)
                        | Err(TransferError::Unverified(_))
                );
                Ok(result)
            },
        );
        channel.stage.set(budget.stage.get());
        let result = match transfer {
            Ok(Ok(result)) => result,
            Ok(Err(outcome)) => return outcome,
            Err(_) if attempted => return Outcome::Unverified,
            Err(error) => return channel.failure(Error::Transport(error)),
        };
        match result {
            Ok(manual::Outcome::RestoreCandidate { target, previous })
                if previous == self.anchor.position =>
            {
                Outcome::Restore(target)
            }
            Ok(manual::Outcome::RestoreCandidate { .. }) => Outcome::Changed,
            Ok(manual::Outcome::Unchanged) => Outcome::Same,
            Ok(manual::Outcome::Published { .. }) => Outcome::Published,
            // After a possible write even a transport error is uncertain.
            Err(TransferError::Unverified(_)) => Outcome::Unverified,
            Err(TransferError::Rejected(Error::InvalidLocal | Error::ReviewOnly)) => {
                Outcome::Changed
            }
            Err(TransferError::Rejected(error)) => channel.failure(error),
        }
    }
}

fn set_now(now: SystemTime) -> Result<Confirmation, Outcome> {
    now.duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs())
        .filter(|time| (1_704_067_200..4_102_444_800).contains(time))
        .map(Confirmation::SetBookOrbitNow)
        .ok_or(Outcome::Clock)
}

#[cfg(test)]
#[test]
fn only_plausible_current_seconds_can_be_sent_as_set_now() {
    use std::time::Duration;
    for seconds in [0, 1_704_067_199, 4_102_444_800] {
        assert!(matches!(
            set_now(UNIX_EPOCH + Duration::from_secs(seconds)),
            Err(Outcome::Clock)
        ));
    }
    assert!(matches!(
        set_now(UNIX_EPOCH + Duration::from_secs(1_800_000_000)),
        Ok(Confirmation::SetBookOrbitNow(1_800_000_000))
    ));
}
