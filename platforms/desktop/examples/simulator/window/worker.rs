//! Only the adapter thread touches the virtual card. It can have one
//! unacknowledged frame, even if the window is hidden for a long time.
use crate::Key;
use sinopia_core::{Display, Frame};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
};

pub(super) enum Event {
    Refresh(Frame),
    Finished,
}

const QUEUE: usize = 8;

pub(super) struct Controls {
    keys: SyncSender<Key>,
    ack: SyncSender<()>,
    closing: Arc<AtomicBool>,
}

impl Controls {
    pub fn press(&self, key: Key) {
        // Never block native events on a slow page or accumulate auto-repeat.
        let _ = self.keys.try_send(key);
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

pub(super) fn start(
    notify: impl Fn(Event) -> bool + Send + 'static,
    run: impl FnOnce(&mut Panel, &mut dyn Iterator<Item = Key>) -> io::Result<()> + Send + 'static,
) -> io::Result<(Controls, JoinHandle<io::Result<()>>)> {
    let (keys, input) = sync_channel(QUEUE);
    let (ack, received) = sync_channel(1);
    let closing = Arc::new(AtomicBool::new(false));
    let controls = Controls {
        keys,
        ack,
        closing: closing.clone(),
    };
    let worker = thread::Builder::new()
        .name("simulator".into())
        .spawn(move || {
            let mut panel = Panel {
                notify: Box::new(notify),
                ack: received,
                cancelled: false,
            };
            let mut keys = input
                .into_iter()
                .take_while(|_| !closing.load(Ordering::Acquire));
            let result = run(&mut panel, &mut keys);
            // Closing during a refresh rejects that frame at the adapter, but
            // is still a normal user exit. Native display errors are returned by open.
            if panel.cancelled { Ok(()) } else { result }
        })?;
    Ok((controls, worker))
}
