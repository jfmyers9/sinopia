//! One job per explicit check. The main task continues polling touch and
//! Power. Cancellation joins the worker before SD unmount or another job.
use super::super::network;
use sinopia_core::ReadingPosition;
use sinopia_esp32::x4::{
    connect::{Form, Networks},
    daily::{Check, Outcome, Reviewer},
};
use sinopia_kosync::{self as sync, Comparison, Error, Request, Response, Sender, TransportError};
use std::{
    fs::File,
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

#[derive(Default)]
pub(super) struct Worker {
    review: Option<Job<(Outcome, Box<Form>)>>,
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
        if self.review.is_some() || self.scan.is_some() {
            return Err(Outcome::Busy);
        }
        Ok(())
    }
    fn spawn(
        &mut self,
        form: Box<Form>,
        run: impl FnOnce(&AtomicBool, &Form) -> Outcome + Send + 'static,
    ) -> Result<(), Outcome> {
        self.ready()?;
        self.returned = None;
        self.review = Some(Job::start(move |stop| (run(stop, &form), form))?);
        Ok(())
    }
}

impl Reviewer for Worker {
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
        #[cfg(feature = "x4-tailnet")]
        let approval = self.approval.clone();
        self.spawn(form, move |stop, form| {
            let cancel = || stop.load(Ordering::Acquire);
            let (ssid, password, origin, user, key) = form.fields();
            if check == Check::Wifi {
                return network::check_wifi(ssid, password, &cancel)
                    .map(|_| Outcome::WifiOk)
                    .unwrap_or_else(transport);
            }
            let Ok(mut file) = File::open(path) else {
                return Outcome::NoBook;
            };
            let budget = network::Budget::new(&cancel);
            let service = if form.bookorbit() {
                sync::Service::BookOrbit
            } else {
                sync::Service::KoSync
            };
            let sender = Http {
                service,
                #[cfg(feature = "x4-tailnet")]
                approval: &approval,
                ssid,
                password,
                origin,
                budget: &budget,
            };
            let comparison = sync::compare_service_at_cancellable(
                sender, &mut file, position, service, user, key, cancel,
            );
            match budget.stage.get() {
                network::Stage::Clock => Outcome::Clock,
                #[cfg(feature = "x4-tailnet")]
                network::Stage::Peer => Outcome::Peer,
                #[cfg(feature = "x4-tailnet")]
                network::Stage::Tailnet(reason) => reason,
                network::Stage::Network => classify(comparison),
            }
        })
    }

    fn poll(&mut self) -> Option<Outcome> {
        if !self.review.as_ref()?.handle.is_finished() {
            return None;
        }
        let result = self.review.take()?.handle.join();
        #[cfg(feature = "x4-tailnet")]
        self.approval.clear();
        match result {
            Ok((outcome, form)) => {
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
        self.returned = None;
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

struct Http<'a> {
    service: sync::Service,
    #[cfg(feature = "x4-tailnet")]
    approval: &'a Approval,
    ssid: &'a str,
    password: &'a str,
    origin: &'a str,
    budget: &'a network::Budget<'a>,
}

impl Sender for Http<'_> {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        if sync::progress_request(&request).map(|(service, _)| service) != Some(self.service) {
            return Err(TransportError::Offline);
        }
        #[cfg(feature = "x4-tailnet")]
        return network::fetch_tailnet(
            self.ssid,
            self.password,
            self.origin,
            request,
            self.budget,
            &|link| self.approval.publish(link),
        );
        #[cfg(not(feature = "x4-tailnet"))]
        network::fetch(self.ssid, self.password, self.origin, request, self.budget)
    }
}

fn transport(error: TransportError) -> Outcome {
    match error {
        TransportError::Timeout => Outcome::Timeout,
        TransportError::TooLarge => Outcome::InvalidReply,
        TransportError::Offline | TransportError::Cancelled => Outcome::Unavailable,
    }
}

fn classify(result: Result<Comparison, Error>) -> Outcome {
    match result {
        Ok(Comparison::Same) => Outcome::Same,
        Ok(Comparison::Ahead) => Outcome::Ahead,
        Ok(Comparison::Behind) => Outcome::Behind,
        Ok(Comparison::Unmapped) => Outcome::Unmapped,
        Ok(Comparison::Missing) => Outcome::Missing,
        Err(Error::Credentials) => Outcome::Credentials,
        Err(Error::InvalidLocal) => Outcome::NoBook,
        Err(Error::Transport(err)) => transport(err),
        Err(_) => Outcome::InvalidReply,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_waits_for_release_and_never_replays_a_stale_reply() {
        let mut worker = Worker::default();
        let released = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&released);
        worker
            .spawn(Box::default(), move |stop, _| {
                while !stop.load(Ordering::Acquire) {
                    thread::yield_now()
                }
                done.store(true, Ordering::Release);
                Outcome::Same
            })
            .unwrap();
        assert_eq!(
            worker.spawn(Box::default(), |_, _| Outcome::Ahead),
            Err(Outcome::Busy)
        );
        assert_eq!(worker.poll(), None);
        worker.cancel();
        assert!(released.load(Ordering::Acquire));
        assert_eq!(worker.poll(), None);
        worker
            .spawn(Box::default(), |_, _| Outcome::Behind)
            .unwrap();
        let start = std::time::Instant::now();
        loop {
            if let Some(result) = worker.poll() {
                assert_eq!(result, Outcome::Behind);
                break;
            }
            assert!(start.elapsed().as_secs() < 3);
            thread::yield_now();
        }
        assert_eq!(worker.poll(), None);
    }
}

#[cfg(test)]
#[path = "workflow.rs"]
mod workflow;
