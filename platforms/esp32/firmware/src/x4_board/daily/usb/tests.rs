use super::*;
use crate::x4_board::daily::{Board, Host};
use std::{cell::Cell, collections::VecDeque, rc::Rc};

#[derive(Default)]
pub(super) struct Driver {
    installed: bool,
    releases: Rc<Cell<usize>>,
    input: VecDeque<u8>,
    reads: Vec<(usize, u32)>,
    output: Vec<u8>,
    fault: bool,
    short: bool,
    stalled: bool,
    flushes: usize,
}

impl Driver {
    pub(super) fn install(&mut self) -> io::Result<()> {
        if self.installed {
            return Err(ErrorKind::AlreadyExists.into());
        }
        self.installed = true;
        Ok(())
    }

    pub(super) fn uninstall(&mut self) {
        assert!(self.installed);
        self.installed = false;
        self.releases.set(self.releases.get() + 1);
    }

    pub(super) fn read(&mut self, buf: &mut [u8], ticks: u32) -> i32 {
        assert!(self.installed && buf.len() <= READ && ticks <= 1);
        self.reads.push((buf.len(), ticks));
        if self.fault {
            return -1;
        }
        let n = buf.len().min(self.input.len());
        for dest in &mut buf[..n] {
            *dest = self.input.pop_front().unwrap();
        }
        n as i32
    }

    pub(super) fn write(&mut self, bytes: &[u8]) -> i32 {
        assert!(self.installed);
        let count = bytes.len() - usize::from(self.short);
        self.output.extend_from_slice(&bytes[..count]);
        count as i32
    }

    pub(super) fn flush(&mut self) -> io::Result<()> {
        self.flushes += 1;
        if self.stalled {
            return Err(ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}

#[test]
fn board_releases_only_its_own_driver_even_on_early_exit() {
    let mut board = Board::open();
    let releases = board.usb.driver.releases.clone();
    board.usb.driver.installed = true;
    let port = board.usb().unwrap();
    assert!(port.open().is_err());
    port.close();
    assert!(board.usb.driver.installed);
    board.usb.driver.installed = false;
    for _ in 0..3 {
        let port = board.usb().unwrap();
        port.open().unwrap();
        assert!(port.open().is_err());
        port.close();
        port.close();
    }
    assert_eq!(releases.get(), 3);
    board.usb().unwrap().open().unwrap();
    drop(board);
    assert_eq!(releases.get(), 4);
}

#[test]
fn stale_data_and_cancelled_prefetch_cannot_enter_a_new_session() {
    let mut port = Serial::default();
    let mut buf = [0; 16];
    port.driver.input.extend([b'x'; RX]);
    assert!(!port.wait(false) && !port.wait(true));
    assert!(port.read(&mut buf).is_err() && port.send(b"test").is_err());
    assert!(port.driver.reads.is_empty());
    port.open().unwrap();
    assert_eq!(port.read(&mut buf).unwrap(), 0);
    port.driver.input.extend(b"old bytes");
    assert!(!port.wait(false));
    assert_eq!(port.driver.input.len(), 9);
    assert!(port.wait(true));
    assert_eq!(port.driver.input.len(), 8);
    port.close();
    port.open().unwrap();
    assert_eq!(port.read(&mut buf).unwrap(), 0);
    assert!(port.driver.output.is_empty());
}

#[test]
fn noisy_or_failed_open_unwinds_and_a_read_error_reaches_the_receiver() {
    let mut port = Serial::default();
    port.driver.input.extend([0; RX + 2 * READ]);
    assert_eq!(port.open().unwrap_err().kind(), ErrorKind::WouldBlock);
    assert_eq!(port.driver.reads.len(), RX / READ + 2);
    assert!(!port.driver.installed);
    port.driver.fault = true;
    assert!(port.open().is_err());
    assert!(!port.driver.installed);
    port.driver.fault = false;
    port.open().unwrap();
    port.driver.fault = true;
    assert!(port.wait(true));
    port.driver.fault = false;
    assert!(port.read(&mut [0]).is_err());
}

#[test]
fn interrupt_wakeup_preserves_bytes_and_only_waits_outside_read() {
    let mut port = Serial::default();
    port.open().unwrap();
    let payload: Vec<_> = (0..1100).map(|i| (i % 251) as u8).collect();
    port.driver.input.extend(&payload);
    assert!(port.wait(true));
    assert_eq!(port.driver.reads.last(), Some(&(1, 1)));
    // A simultaneous key can take priority and defer the poll.
    let before = port.driver.reads.len();
    assert!(port.wait(true));
    assert_eq!(port.read(&mut []).unwrap(), 0);
    assert_eq!(port.driver.reads.len(), before);
    let mut out = [0; 1100];
    let mut offset = 0;
    for expected in [512, 512, 76, 0] {
        let n = port.read(&mut out[offset..]).unwrap();
        assert_eq!(n, expected);
        offset += n;
    }
    assert_eq!(out.as_slice(), payload);
    assert!(port.driver.reads[before..].iter().all(|&(_, t)| t == 0));
    assert_eq!(port.read(&mut [0]).unwrap(), 0);
}

#[test]
fn continuous_traffic_periodically_returns_to_normal_input_sleep() {
    let mut port = Serial::default();
    port.open().unwrap();
    port.driver.input.extend([1; 65]);
    for _ in 0..64 {
        assert!(port.wait(true));
        assert_eq!(port.read(&mut [0]).unwrap(), 1);
    }
    assert!(!port.wait(true));
    assert!(port.wait(true));
}

#[test]
fn short_or_stalled_replies_are_never_retried() {
    let mut port = Serial::default();
    port.open().unwrap();
    assert!(port.send(&[]).is_err());
    assert!(port.send(&[0; 65]).is_err());
    assert!(port.driver.output.is_empty());
    let line = b"SNP1 0123456789abcdef READY\n";
    port.send(line).unwrap();
    assert_eq!(port.driver.output, line);
    assert_eq!(port.driver.flushes, 1);
    port.driver.output.clear();
    port.driver.short = true;
    assert!(port.send(line).is_err());
    assert_eq!(port.driver.output, &line[..line.len() - 1]);
    assert_eq!(port.driver.flushes, 1);
    port.driver.output.clear();
    port.driver.short = false;
    port.driver.stalled = true;
    assert_eq!(port.send(line).unwrap_err().kind(), ErrorKind::TimedOut);
    assert_eq!(port.driver.output, line);
    assert_eq!(port.driver.flushes, 2);
    port.close();
    assert!(!port.driver.installed);
}
