//! Only the adapter thread touches the virtual card. It can have one
//! unacknowledged frame, even if the window is hidden for a long time.
use crate::Key;
use sinopia_core::{Display, Frame};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    thread::{self, JoinHandle},
};

pub(super) enum Event {
    Refresh(Frame),
    Finished,
}

const BUTTON_QUEUE: usize = 8;
// A field may redraw after every character. Reserve room for a burst of
// typing plus corrections and Enter while waiting on slow refreshes.
const QUEUE: usize = if cfg!(feature = "networking") {
    512
} else {
    BUTTON_QUEUE
};

pub(super) struct Controls {
    keys: SyncSender<Key>,
    pending: Arc<AtomicUsize>,
    request: Arc<AtomicUsize>,
    ack: SyncSender<()>,
    closing: Arc<AtomicBool>,
}

impl Controls {
    // A pointer action belongs to exactly one input request. An empty
    // queue alone is insufficient: the adapter could be processing a key,
    // loading a book or waiting for the window to present the next frame.
    pub fn ticket(&self) -> Option<usize> {
        if self.pending.load(Ordering::Acquire) != 0 {
            return None;
        }
        let request = self.request.load(Ordering::Acquire);
        (request & 1 == 1).then_some(request)
    }

    pub fn press(&self, key: Key, editing: bool) -> io::Result<()> {
        // One producer. Keep the original short button queue outside fields.
        // Never block winit, since the consumer can be waiting for its redraw.
        if !editing && self.pending.load(Ordering::Relaxed) >= BUTTON_QUEUE {
            return Ok(());
        }
        self.pending.fetch_add(1, Ordering::Relaxed);
        if let Err(error) = self.keys.try_send(key) {
            self.pending.fetch_sub(1, Ordering::Relaxed);
            if editing && matches!(error, TrySendError::Full(_)) {
                // Fail closed rather than submitting a silently shortened value.
                return Err(io::Error::other(
                    "BookOrbit input queue full. Editing cancelled.",
                ));
            }
        }
        Ok(())
    }

    pub fn presented(&self) -> io::Result<()> {
        self.ack.try_send(()).map_err(io::Error::other)
    }
}

impl Drop for Controls {
    fn drop(&mut self) {
        // Discard buffered input before disconnecting both possible waits.
        self.closing.store(true, Ordering::Release);
    }
}

pub(super) struct Panel {
    notify: Box<dyn Fn(Event) -> bool + Send>,
    ack: Receiver<()>,
    cancelled: bool,
}

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        let mut copy = Frame::with_format(
            frame.width() as u16,
            frame.height() as u16,
            frame.format(),
            frame.pixels().len(),
        )
        .map_err(io::Error::other)?;
        for (dst, src) in copy
            .rows_mut()
            .zip(frame.pixels().chunks_exact(frame.stride()))
        {
            dst.copy_from_slice(src);
        }
        if !(self.notify)(Event::Refresh(copy)) || self.ack.recv().is_err() {
            self.cancelled = true;
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Simulator closed",
            ));
        }
        Ok(())
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        // Also wake a waiting event loop on adapter EOF, error or panic.
        (self.notify)(Event::Finished);
    }
}

#[cfg(test)]
pub(super) fn start(
    notify: impl Fn(Event) -> bool + Send + 'static,
    run: impl FnOnce(&mut Panel, &mut dyn Iterator<Item = Key>) -> io::Result<()> + Send + 'static,
) -> io::Result<(Controls, JoinHandle<io::Result<()>>)> {
    start_with_idle(false, notify, run)
}

pub(super) fn start_with_idle(
    idle: bool,
    notify: impl Fn(Event) -> bool + Send + 'static,
    run: impl FnOnce(&mut Panel, &mut dyn Iterator<Item = Key>) -> io::Result<()> + Send + 'static,
) -> io::Result<(Controls, JoinHandle<io::Result<()>>)> {
    let (keys, input) = sync_channel(QUEUE);
    let (ack, received) = sync_channel(1);
    let closing = Arc::new(AtomicBool::new(false));
    let pending = Arc::new(AtomicUsize::new(0));
    let request = Arc::new(AtomicUsize::new(0));
    let controls = Controls {
        keys,
        pending: pending.clone(),
        request: request.clone(),
        ack,
        closing: closing.clone(),
    };
    let trace_input = std::env::var_os("SINOPIA_SIMULATOR_TRACE_INPUT").is_some();
    let worker = thread::Builder::new()
        .name("simulator".into())
        .spawn(move || {
            let mut panel = Panel {
                notify: Box::new(notify),
                ack: received,
                cancelled: false,
            };
            let mut waiting = false;
            let mut keys = std::iter::from_fn(move || {
                // Odd only while waiting. Retire the ticket before the
                // single producer can observe an empty queue again.
                if !waiting {
                    request.fetch_add(1, Ordering::Release);
                    if trace_input {
                        eprintln!("Simulator input ready");
                    }
                }
                // Idle work never presents. Keep the same contact ticket
                // across timeouts so a long press can still be released.
                let key = if idle {
                    let ms = if waiting { 50 } else { 500 };
                    match input.recv_timeout(std::time::Duration::from_millis(ms)) {
                        Ok(key) => Some(key),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            waiting = true;
                            return Some(Key::Idle);
                        }
                        Err(_) => None,
                    }
                } else {
                    input.recv().ok()
                };
                waiting = false;
                request.fetch_add(1, Ordering::Release);
                let key = key?;
                pending.fetch_sub(1, Ordering::Release);
                (!closing.load(Ordering::Acquire)).then_some(key)
            })
            .fuse();
            let result = run(&mut panel, &mut keys);
            // Closing during a refresh rejects that frame at the adapter, but
            // is still a normal user exit. Native display errors are returned by open.
            if panel.cancelled { Ok(()) } else { result }
        })?;
    Ok((controls, worker))
}
