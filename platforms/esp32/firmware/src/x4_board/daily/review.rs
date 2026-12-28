//! Separate jobs for review and confirmation. The main task continues polling touch and
//! Power. Cancellation joins the worker before SD unmount or another job.
use super::super::network;
use sinopia_core::{BookId, ReadingPosition};
use sinopia_esp32::x4::{
    connect::{Form, Networks},
    daily::{Check, Outcome, Reviewer, Transfer},
};
use sinopia_kosync::{self as sync, Comparison, Error, Request, Response, Sender, TransportError};
use std::{
    cell::Cell,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

#[cfg(feature = "x4-tailnet")]
#[derive(Default)]
struct Approval(std::sync::Mutex<Option<Vec<u8>>>);

#[cfg(feature = "x4-tailnet")]
impl Approval {
    fn clear(&self) {
        if let Some(mut link) = self.0.lock().unwrap().take() {
            link.fill(0);
        }
    }

    fn publish(&self, link: &str) {
        self.clear();
        let mut bytes = Vec::new();
        if link.len() < 256 && bytes.try_reserve_exact(link.len()).is_ok() {
            bytes.extend_from_slice(link.as_bytes());
        }
        *self.0.lock().unwrap() = Some(bytes);
    }
}

mod catalog;
#[cfg(test)]
mod tests;
mod transfer;
use sinopia_esp32::x4::daily::catalog::Reply;
#[cfg(test)]
type Fixture = std::sync::Mutex<dyn Sender + Send>;
use transfer::Offer;

enum Report {
    Checked(Outcome, Box<Form>),
    Offered(Box<Offer>),
    Confirmed(Outcome),
}

#[derive(Default)]
pub(super) struct Worker {
    review: Option<Job<Report>>,
    catalog: Option<Job<Reply>>,
    pending: Option<Box<Offer>>,
    #[cfg(test)]
    fixture: Option<Arc<Fixture>>,
    returned: Option<Box<Form>>,
    scan: Option<Job<Result<Networks, Outcome>>>,
    #[cfg(feature = "x4-tailnet")]
    approval: Arc<Approval>,
}

struct Job<T> {
    stop: Arc<AtomicBool>,
    handle: thread::JoinHandle<T>,
}

impl<T: Send + 'static> Job<T> {
    fn start(run: impl FnOnce(&AtomicBool) -> T + Send + 'static) -> Result<Self, Outcome> {
        let stop = Arc::new(AtomicBool::new(false));
        let token = Arc::clone(&stop);
        // Match the device reader's 48 KiB EPUB stack. Unoptimized host
        // tests have much larger debug frames. Release tests use the limit.
        let stack = if cfg!(all(test, debug_assertions)) {
            1024 * 1024
        } else {
            48 * 1024
        };
        let handle = thread::Builder::new()
            .stack_size(stack)
            .spawn(move || {
                let outcome = run(&token);
                #[cfg(not(test))]
                crate::memory::checkpoint("review-complete");
                outcome
            })
            .map_err(|_| Outcome::Busy)?;
        Ok(Self { stop, handle })
    }
    fn cancel(self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.handle.join();
    }
}

impl Worker {
    fn ready(&self) -> Result<(), Outcome> {
        if self.catalog.is_some()
            || self.review.is_some()
            || self.scan.is_some()
            || self.pending.is_some()
        {
            return Err(Outcome::Busy);
        }
        Ok(())
    }
    fn spawn(
        &mut self,
        run: impl FnOnce(&Channel<'_>) -> Report + Send + 'static,
    ) -> Result<(), Outcome> {
        self.ready()?;
        self.returned = None;
        #[cfg(feature = "x4-tailnet")]
        let approval = self.approval.clone();
        #[cfg(test)]
        let fixture = self.fixture.clone();
        self.review = Some(Job::start(move |stop| {
            run(&Channel {
                stop,
                #[cfg(test)]
                fixture: fixture.as_deref(),
                stage: Cell::new(network::Stage::Network),
                #[cfg(feature = "x4-tailnet")]
                approval: &approval,
                #[cfg(feature = "x4-tailnet")]
                resolved: Cell::default(),
            })
        })?);
        Ok(())
    }
}

impl Reviewer for Worker {
    fn supports_reading_time(&self) -> bool {
        true
    }

    fn send_time(
        &mut self,
        form: Box<Form>,
        root: &Path,
        path: &Path,
        book: BookId,
    ) -> Result<(), Outcome> {
        if !form.reading_time_upload() {
            return Err(Outcome::Unavailable);
        }
        let device = self.profile_device().ok_or(Outcome::Identity)?;
        let root = root.to_owned();
        let path = path.to_owned();
        self.spawn(move |channel| {
            let result = channel.upload_time(&form, &root, &path, book, device);
            Report::Confirmed(result.unwrap_or_else(|e| e))
        })
    }

    fn start_catalog(
        &mut self,
        form: Box<Form>,
        path: String,
        epub: bool,
        root: &Path,
    ) -> Result<(), Outcome> {
        self.ready()?;
        self.returned = None;
        let root = root.to_owned();
        #[cfg(feature = "x4-tailnet")]
        let approval = self.approval.clone();
        self.catalog = Some(Job::start(move |stop| {
            let login = |_link: &str| {
                #[cfg(feature = "x4-tailnet")]
                approval.publish(_link);
            };
            catalog::get(
                form,
                path,
                epub,
                &root,
                &|| stop.load(Ordering::Acquire),
                &login,
            )
        })?);
        Ok(())
    }

    fn poll_catalog(&mut self) -> Option<Reply> {
        if !self.catalog.as_ref()?.handle.is_finished() {
            return None;
        }
        let result = self.catalog.take()?.handle.join();
        #[cfg(feature = "x4-tailnet")]
        self.approval.clear();
        Some(result.unwrap_or(Reply::Stopped))
    }

    fn profile_device(&self) -> Option<[u8; 6]> {
        #[cfg(test)]
        {
            Some([2, 4, 6, 8, 10, 12])
        }
        #[cfg(not(test))]
        {
            network::profile_device()
        }
    }

    fn discovery(&self) -> bool {
        true
    }
    fn start_scan(&mut self) -> Result<(), Outcome> {
        self.ready()?;
        self.scan = Some(Job::start(|stop| {
            network::scan(&|| stop.load(Ordering::Acquire)).map_err(transport)
        })?);
        Ok(())
    }
    fn poll_scan(&mut self) -> Option<Result<Networks, Outcome>> {
        if !self.scan.as_ref()?.handle.is_finished() {
            return None;
        }
        Some(
            self.scan
                .take()?
                .handle
                .join()
                .unwrap_or(Err(Outcome::Unavailable)),
        )
    }

    #[cfg(feature = "x4-tailnet")]
    fn persistent_tailnet(&self) -> bool {
        true
    }

    #[cfg(feature = "x4-tailnet")]
    fn forget_tailnet(&mut self) -> bool {
        self.ready().is_ok() && network::forget_tailnet()
    }

    fn tailnet(&self) -> bool {
        cfg!(feature = "x4-tailnet")
    }

    #[cfg(feature = "x4-tailnet")]
    fn take_login(&mut self) -> Option<Vec<u8>> {
        self.approval.0.lock().unwrap().take()
    }

    fn begin(
        &mut self,
        check: Check,
        form: Box<Form>,
        path: &Path,
        position: ReadingPosition,
    ) -> Result<(), Outcome> {
        let path = path.to_owned();
        self.spawn(move |channel| {
            let outcome = channel.compare(check, &form, &path, position);
            Report::Checked(outcome, form)
        })
    }

    fn begin_at(
        &mut self,
        check: Check,
        form: Box<Form>,
        path: &Path,
        book: BookId,
        position: ReadingPosition,
    ) -> Result<(), Outcome> {
        if check != Check::Progress {
            return self.begin(check, form, path, position);
        }
        self.ready()?;
        let device = self.profile_device().ok_or(Outcome::Identity)?;
        let path = path.to_owned();
        self.spawn(move |channel| channel.review(form, path, book, position, device))
    }

    fn upload(&self) -> Option<Transfer> {
        self.pending.as_ref().map(|offer| offer.upload())
    }

    fn server_position(&self) -> Option<ReadingPosition> {
        self.pending.as_deref().and_then(Offer::server_position)
    }

    fn passages(&self) -> Option<(&str, Option<&str>)> {
        self.pending.as_deref().map(Offer::passages)
    }

    fn confirm(
        &mut self,
        action: Transfer,
        path: &Path,
        book: BookId,
        position: ReadingPosition,
    ) -> Result<(), Outcome> {
        // Consume even on a stale selection or failure to start the job.
        let offer = self.pending.take().ok_or(Outcome::Changed)?;
        let confirmation = offer.validate(action, path, book, position)?;
        self.spawn(move |channel| Report::Confirmed(offer.confirm(channel, confirmation)))
    }

    fn poll(&mut self) -> Option<Outcome> {
        if !self.review.as_ref()?.handle.is_finished() {
            return None;
        }
        let result = self.review.take()?.handle.join();
        #[cfg(feature = "x4-tailnet")]
        self.approval.clear();
        match result {
            Ok(Report::Offered(offer)) => {
                let outcome = offer.outcome();
                self.pending = Some(offer);
                Some(outcome)
            }
            Ok(Report::Confirmed(outcome)) => Some(outcome),
            Ok(Report::Checked(outcome, form)) => {
                self.returned = Some(form);
                Some(outcome)
            }
            Err(_) => Some(Outcome::Unavailable),
        }
    }

    fn take_form(&mut self) -> Option<Box<Form>> {
        self.returned.take()
    }

    fn cancel(&mut self) {
        self.pending = None;
        self.returned = None;
        if let Some(job) = self.catalog.take() {
            job.cancel();
            #[cfg(feature = "x4-tailnet")]
            self.approval.clear();
        }
        if let Some(job) = self.scan.take() {
            job.cancel();
        }
        if let Some(job) = self.review.take() {
            job.cancel();
            #[cfg(feature = "x4-tailnet")]
            self.approval.clear();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct Channel<'a> {
    stop: &'a AtomicBool,
    #[cfg(test)]
    fixture: Option<&'a Fixture>,
    stage: Cell<network::Stage>,
    #[cfg(feature = "x4-tailnet")]
    approval: &'a Approval,
    #[cfg(feature = "x4-tailnet")]
    resolved: Cell<Option<String>>,
}

impl Channel<'_> {
    fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn failure(&self, error: Error) -> Outcome {
        match self.stage.get() {
            network::Stage::Clock => Outcome::Clock,
            // A private lookup or connection deadline says nothing about
            // whether a peer exists or the route is configured correctly.
            #[cfg(feature = "x4-tailnet")]
            network::Stage::Peer | network::Stage::Tailnet(Outcome::Tunnel | Outcome::Transfer)
                if error == Error::Transport(TransportError::Timeout) =>
            {
                Outcome::TailnetTimeout
            }
            #[cfg(feature = "x4-tailnet")]
            network::Stage::Peer => Outcome::Peer,
            #[cfg(feature = "x4-tailnet")]
            network::Stage::Tailnet(reason) => reason,
            network::Stage::Network => match error {
                Error::Credentials => Outcome::Credentials,
                Error::InvalidLocal => Outcome::NoBook,
                Error::ReviewOnly => Outcome::Unmapped,
                Error::Changed | Error::WrongDocument => Outcome::Changed,
                Error::Transport(err) => transport(err),
                _ => Outcome::InvalidReply,
            },
        }
    }

    fn compare(
        &self,
        check: Check,
        form: &Form,
        path: &Path,
        position: ReadingPosition,
    ) -> Outcome {
        let (ssid, password, _, user, key) = form.fields();
        let cancel = || self.cancelled();
        if check == Check::Wifi {
            return network::check_wifi(ssid, password, &cancel)
                .map(|_| Outcome::WifiOk)
                .unwrap_or_else(transport);
        }
        if check == Check::Tailscale {
            #[cfg(feature = "x4-tailnet")]
            if form.uses_tailnet() {
                let budget = network::Budget::new(&cancel);
                let result =
                    network::sign_in(ssid, password, &budget, &|link| self.approval.publish(link));
                self.stage.set(budget.stage.get());
                return result
                    .map(|()| Outcome::SignedIn)
                    .unwrap_or_else(|err| self.failure(Error::Transport(err)));
            }
            return Outcome::Unavailable;
        }
        if check == Check::Account {
            let mut http = Http::new(self, form, false);
            http.login = true;
            let service = http.service;
            return sync::Client::loopback(http, 1, service, user, key, "Sinopia", "x4")
                .and_then(|mut client| client.authorize())
                .map(|()| Outcome::AccountOk)
                .unwrap_or_else(|err| self.failure(err));
        }
        let Ok(mut file) = std::fs::File::open(path) else {
            return Outcome::NoBook;
        };
        let sender = Http::new(self, form, false);
        let service = sender.service;
        sync::compare_service_at_cancellable(
            sender, &mut file, position, service, user, key, cancel,
        )
        .map(classify)
        .unwrap_or_else(|error| self.failure(error))
    }
}

struct Http<'a> {
    channel: &'a Channel<'a>,
    form: &'a Form,
    service: sync::Service,
    allow_put: bool,
    login: bool,
    stats: bool,
    operation: Option<&'a mut dyn Sender>,
}

impl<'a> Http<'a> {
    fn new(channel: &'a Channel<'a>, form: &'a Form, allow_put: bool) -> Self {
        let service = if form.bookorbit() {
            sync::Service::BookOrbit
        } else {
            sync::Service::KoSync
        };
        Self {
            channel,
            form,
            service,
            allow_put,
            login: false,
            stats: false,
            operation: None,
        }
    }

    fn authorize(&mut self, request: &Request) -> Result<(), TransportError> {
        if self.stats {
            return (self.service == sync::Service::BookOrbit
                && sync::page_stats_request(request).is_some())
            .then_some(())
            .ok_or(TransportError::Offline);
        }
        if self.login {
            return (sync::auth_request(request) == Some(self.service))
                .then_some(())
                .ok_or(TransportError::Offline);
        }
        let service = match request.method {
            "GET" => sync::progress_request(request),
            "PUT" if std::mem::take(&mut self.allow_put) => sync::progress_put(request),
            _ => None,
        };
        if service.map(|(s, _)| s) != Some(self.service) {
            return Err(TransportError::Offline);
        }
        Ok(())
    }
}

impl Sender for Http<'_> {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        self.authorize(&request)?;
        #[cfg(test)]
        if let Some(fixture) = self.channel.fixture {
            #[cfg(feature = "x4-tailnet")]
            if self.form.uses_tailnet() {
                self.channel
                    .resolved
                    .set(Some(self.form.fields().2.to_owned()));
            }
            return fixture.lock().unwrap().send(request);
        }
        if let Some(operation) = &mut self.operation {
            return operation.send(request);
        }
        // Initial comparisons release everything before offering a choice.
        let cancel = || self.channel.cancelled();
        let budget = network::Budget::new(&cancel);
        let (ssid, password, origin, _, _) = self.form.fields();
        let result = if self.form.uses_tailnet() {
            #[cfg(feature = "x4-tailnet")]
            {
                network::fetch_tailnet(ssid, password, origin, request, &budget, &|link| {
                    self.channel.approval.publish(link)
                })
                .map(|(response, resolved)| {
                    self.channel.resolved.set(Some(resolved));
                    response
                })
            }
            #[cfg(not(feature = "x4-tailnet"))]
            Err(TransportError::Offline)
        } else {
            network::fetch(ssid, password, origin, request, &budget)
        };
        self.channel.stage.set(budget.stage.get());
        result
    }
}

fn transport(error: TransportError) -> Outcome {
    match error {
        TransportError::Timeout => Outcome::Timeout,
        TransportError::TooLarge => Outcome::InvalidReply,
        TransportError::Offline | TransportError::Cancelled => Outcome::Unavailable,
    }
}

fn classify(comparison: Comparison) -> Outcome {
    match comparison {
        Comparison::Same => Outcome::Same,
        Comparison::Ahead => Outcome::Ahead,
        Comparison::Behind => Outcome::Behind,
        Comparison::Unmapped => Outcome::Unmapped,
        Comparison::Missing => Outcome::Missing,
    }
}

#[cfg(test)]
#[path = "workflow.rs"]
mod workflow;
