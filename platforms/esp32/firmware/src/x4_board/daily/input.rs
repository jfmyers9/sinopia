//! Keep the debouncer running while the reader is blocked on layout, BUSY
//! or the card. Only key state crosses tasks. Touch, SPI and SD stay local.
use super::super::idle;
use sinopia_esp32::{
    waveshare::Buttons,
    x4::{daily::Input, input::PageKeys},
};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

type Levels = (bool, bool, bool);

// Always poll controls at their usual cadence. While building a new word
// index, run the next 64-record step without sleeping for a button interval
// every time. Still yield to the RTOS at least once per 32 batches.
#[derive(Default)]
pub(super) struct IndexPacer(u8);

impl IndexPacer {
    pub(super) fn should_sleep(&mut self, validating: bool) -> bool {
        if !validating || self.0 == 31 {
            self.0 = 0;
            true
        } else {
            self.0 += 1;
            false
        }
    }
}

#[derive(Default)]
pub(super) struct HomeTap(Option<Instant>);

impl HomeTap {
    const WINDOW: Duration = Duration::from_millis(400);

    pub(super) fn sample(&mut self, now: Instant, input: Option<Input>) -> Option<Input> {
        match (self.0, input) {
            (None, Some(Input::Home)) => {
                self.0 = Some(now);
                None
            }
            (Some(first), Some(Input::Home)) if now.duration_since(first) <= Self::WINDOW => {
                self.0 = None;
                Some(Input::ToggleFrontlight)
            }
            (Some(first), None) if now.duration_since(first) < Self::WINDOW => None,
            (Some(_), None | Some(Input::Home)) => {
                self.0 = None;
                Some(Input::Home)
            }
            (_, input) => {
                self.0 = None;
                input
            }
        }
    }
}

struct State {
    keys: PageKeys,
    timer: idle::Idle,
    held: bool,
    pending: Option<(u64, Input)>,
    stop: bool,
}

impl State {
    fn new() -> Self {
        Self {
            keys: PageKeys::default(),
            timer: idle::Idle::new(0),
            held: false,
            pending: None,
            stop: false,
        }
    }

    fn expire(&mut self, now: u64) {
        // The measured full step takes up to 2.48 s. Don't replay a key
        // after a stalled refresh or let it displace fresh input.
        if self
            .pending
            .is_some_and(|(at, _)| now.saturating_sub(at) > 3000)
        {
            self.pending = None;
        }
    }

    fn sample(&mut self, now: u64, (left, right, power): Levels) {
        self.expire(now);
        self.held = !left || !right || !power;
        if !left || !right {
            self.timer.activity(now);
        }
        if !power {
            self.keys = PageKeys::default();
            self.pending = None;
        } else if let Some(event) = self.keys.sample(left, right) {
            self.timer.activity(now);
            // Keep the first completed gesture only. Further releases
            // still advance debounce, but cannot build a backlog of turns.
            self.pending.get_or_insert((now, Input::Reader(event)));
        }
        if self.timer.sample(now, power).is_some() {
            self.pending = Some((now, Input::Sleep));
        }
    }

    fn take(&mut self, now: u64) -> (Option<Input>, bool) {
        self.expire(now);
        let input = self.pending.take().map(|(_, input)| input);
        (input, self.held || input.is_some())
    }

    fn after_refresh(&mut self, now: u64, page_turn: bool) {
        self.timer.activity(now);
        if !page_turn {
            self.keys.cancel_unreleased();
            if matches!(self.pending, Some((_, Input::Reader(_)))) {
                self.pending = None;
            }
        }
    }
}

pub(super) struct Poller {
    state: Arc<Mutex<State>>,
    worker: Option<thread::JoinHandle<()>>,
    start: Instant,
}

impl Poller {
    pub(super) fn start(levels: fn() -> Levels) -> Self {
        let start = Instant::now();
        let state = Arc::new(Mutex::new(State::new()));
        let shared = Arc::clone(&state);
        let worker = thread::Builder::new().stack_size(6144).spawn(move || {
            loop {
                {
                    let mut state = shared.lock().unwrap();
                    if state.stop {
                        break;
                    }
                    state.sample(start.elapsed().as_millis() as u64, levels());
                }
                thread::sleep(Duration::from_millis(Buttons::POLL_MS));
            }
        });
        if worker.is_err() {
            println!("X4 using foreground key polling");
        }
        Self {
            state,
            worker: worker.ok(),
            start,
        }
    }

    pub(super) fn take(&self, fallback: impl FnOnce() -> Levels) -> (Option<Input>, bool) {
        let mut state = self.state.lock().unwrap();
        let now = self.start.elapsed().as_millis() as u64;
        if self.worker.is_none() {
            state.sample(now, fallback());
        }
        state.take(now)
    }

    pub(super) fn set_sleep(&self, minutes: u8) {
        self.state.lock().unwrap().timer.set_interval(minutes);
    }

    #[cfg(not(test))]
    pub(super) fn held(&self) -> bool {
        self.state.lock().unwrap().held
    }

    pub(super) fn activity(&self) {
        self.state
            .lock()
            .unwrap()
            .timer
            .activity(self.start.elapsed().as_millis() as u64);
    }

    pub(super) fn after_refresh(&self, page_turn: bool) {
        self.state.lock().unwrap().after_refresh(
            self.start.elapsed().as_millis() as u64,
            page_turn && self.worker.is_some(),
        );
    }
}

impl Drop for Poller {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.state.lock().unwrap().stop = true;
            let _ = worker.join();
        }
    }
}

pub(super) mod keyboard;
