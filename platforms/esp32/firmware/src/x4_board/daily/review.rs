//! One job per explicit check. The main task continues polling touch and
//! Power. Cancellation joins the worker before SD unmount or another job.
use super::super::network;
use sinopia_core::ReadingPosition;
use sinopia_esp32::x4::{
    connect::Form,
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
pub(super) struct Worker(Option<Job>, #[cfg(feature = "x4-tailnet")] Arc<Approval>);

struct Job {
    stop: Arc<AtomicBool>,
    handle: thread::JoinHandle<Outcome>,
}

impl Worker {
    fn spawn(
        &mut self,
        run: impl FnOnce(&AtomicBool) -> Outcome + Send + 'static,
    ) -> Result<(), Outcome> {
        if self.0.is_some() {
            return Err(Outcome::Busy);
        }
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
        self.0 = Some(Job { stop, handle });
        Ok(())
    }
}

impl Reviewer for Worker {
    fn tailnet(&self) -> bool {
        cfg!(feature = "x4-tailnet")
    }

    #[cfg(feature = "x4-tailnet")]
    fn take_login(&mut self) -> Option<Vec<u8>> {
        self.1.0.lock().unwrap().take()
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
        let approval = self.1.clone();
        self.spawn(move |stop| {
            let cancel = || stop.load(Ordering::Acquire);
            let (ssid, password, origin, user, key) = form.fields();
            if check == Check::Wifi {
                return network::check_wifi(ssid, password, &cancel)
                    .map(|_| Outcome::WifiOk)
                    .unwrap_or_else(transport);
            }
            if cancel() || !utc_seconds(form.utc()).is_some_and(set_clock) {
                return Outcome::Clock;
            }
            let Ok(mut file) = File::open(path) else {
                return Outcome::NoBook;
            };
            let sender = Http {
                #[cfg(feature = "x4-tailnet")]
                peer: form.peer(),
                #[cfg(feature = "x4-tailnet")]
                approval: &approval,
                ssid,
                password,
                origin,
                cancel: &cancel,
            };
            classify(sync::compare_at_cancellable(
                sender, &mut file, position, user, key, cancel,
            ))
        })
    }

    fn poll(&mut self) -> Option<Outcome> {
        if !self.0.as_ref()?.handle.is_finished() {
            return None;
        }
        let result = self.0.take()?.handle.join().unwrap_or(Outcome::Unavailable);
        #[cfg(feature = "x4-tailnet")]
        self.1.clear();
        Some(result)
    }

    fn cancel(&mut self) {
        if let Some(job) = self.0.take() {
            job.stop.store(true, Ordering::Release);
            let _ = job.handle.join();
            #[cfg(feature = "x4-tailnet")]
            self.1.clear();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct Http<'a> {
    #[cfg(feature = "x4-tailnet")]
    peer: Option<std::net::Ipv4Addr>,
    #[cfg(feature = "x4-tailnet")]
    approval: &'a Approval,
    ssid: &'a str,
    password: &'a str,
    origin: &'a str,
    cancel: &'a dyn Fn() -> bool,
}

impl Sender for Http<'_> {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        #[cfg(feature = "x4-tailnet")]
        return network::fetch_tailnet(
            self.ssid,
            self.password,
            self.origin,
            self.peer.ok_or(TransportError::Offline)?,
            request,
            self.cancel,
            &|link| self.approval.publish(link),
        );
        #[cfg(not(feature = "x4-tailnet"))]
        network::fetch(self.ssid, self.password, self.origin, request, self.cancel)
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

// Interpret YYYYMMDDhhmm strictly as user-confirmed UTC. Never normalize
// an invalid date or use the server's time to validate its own certificate.
fn utc_seconds(input: &str) -> Option<i64> {
    if input.len() != 12 || !input.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year: i64 = input[..4].parse().ok()?;
    let month: usize = input[4..6].parse().ok()?;
    let day: i64 = input[6..8].parse().ok()?;
    let hour: i64 = input[8..10].parse().ok()?;
    let minute: i64 = input[10..].parse().ok()?;
    if !(2024..2100).contains(&year) || hour > 23 || minute > 59 {
        return None;
    }
    // The only century year in 1970..2100 is 2000, a leap year.
    let months = [
        31,
        28 + i64::from(year % 4 == 0),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&month) || !(1..=months[month - 1]).contains(&day) {
        return None;
    }
    let days =
        (year - 1970) * 365 + (year - 1969) / 4 + months[..month - 1].iter().sum::<i64>() + day - 1;
    Some(((days * 24 + hour) * 60 + minute) * 60)
}

#[cfg(not(test))]
#[allow(unsafe_code)]
fn set_clock(seconds: i64) -> bool {
    let time = esp_idf_sys::timeval {
        tv_sec: seconds,
        tv_usec: 0,
    };
    // SAFETY: IDF copies the supplied timeval synchronously. No timezone.
    unsafe { esp_idf_sys::settimeofday(&time, core::ptr::null()) == 0 }
}

#[cfg(test)]
fn set_clock(_: i64) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utc_rejects_impossible_and_untrusted_dates() {
        assert_eq!(utc_seconds("202401010000"), Some(1_704_067_200));
        assert_eq!(utc_seconds("202402291230"), Some(1_709_209_800));
        assert_eq!(utc_seconds("209912312359"), Some(4_102_444_740));
        for invalid in [
            "202302281200",
            "202502291230",
            "202404310000",
            "202400010000",
            "202401000000",
            "202401012400",
            "202401012360",
            "2024-01-01",
            "210001010000",
        ] {
            assert_eq!(utc_seconds(invalid), None);
        }
    }

    #[test]
    fn cancellation_waits_for_release_and_never_replays_a_stale_reply() {
        let mut worker = Worker::default();
        let released = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&released);
        worker
            .spawn(move |stop| {
                while !stop.load(Ordering::Acquire) {
                    thread::yield_now()
                }
                done.store(true, Ordering::Release);
                Outcome::Same
            })
            .unwrap();
        assert_eq!(worker.spawn(|_| Outcome::Ahead), Err(Outcome::Busy));
        assert_eq!(worker.poll(), None);
        worker.cancel();
        assert!(released.load(Ordering::Acquire));
        assert_eq!(worker.poll(), None);
        worker.spawn(|_| Outcome::Behind).unwrap();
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
