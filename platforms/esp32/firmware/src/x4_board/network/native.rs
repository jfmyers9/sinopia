//! The joined review worker owns one native context. The bridge never owns
//! Rust buffers and must return promptly on pending I/O. Only close may
//! block on task termination, with a native timeout.
use super::{Budget, Duration, Error, Instant, Result, http::Stream, tunnel::Provider};
use sinopia_esp32::x4::daily::Outcome;
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    net::SocketAddrV4,
    ptr,
};

unsafe extern "C" {
    fn sinopia_ml_forget() -> c_int;
    fn sinopia_ml_storage_failed() -> c_int;
    fn sinopia_ml_open(name: *const c_char) -> *mut c_void;
    fn sinopia_ml_resolve(ctx: *mut c_void, out: *mut c_char, cap: usize) -> u32;
    fn sinopia_ml_poll(ctx: *mut c_void, url: *mut c_char, cap: usize) -> c_int;
    fn sinopia_ml_connect(
        ctx: *mut c_void,
        peer_host_order: u32,
        port: u16,
        fqdn: *const c_char,
    ) -> c_int;
    fn sinopia_ml_verified(ctx: *mut c_void) -> c_int;
    fn sinopia_ml_write(ctx: *mut c_void, data: *const u8, len: usize) -> c_int;
    fn sinopia_ml_read(ctx: *mut c_void, data: *mut u8, len: usize) -> c_int;
    fn sinopia_ml_disconnect(ctx: *mut c_void) -> c_int;
    fn sinopia_ml_close(ctx: *mut c_void) -> c_int;
}

pub(super) fn forget() -> bool {
    // SAFETY: Called under the station guard, with no live worker. The C
    // adapter also refuses after a client stop timeout.
    unsafe { sinopia_ml_forget() == 0 }
}

pub(super) const APPROVAL: Duration = Duration::from_secs(180);
const URL_CAP: usize = 256; // MICROLINK_AUTH_URL_MAX, including NUL

fn login_url(bytes: &[u8]) -> Result<&str> {
    let url = CStr::from_bytes_until_nul(bytes)
        .ok()
        .and_then(|s| s.to_str().ok())
        .ok_or(Error::Offline)?;
    let token = url
        .strip_prefix("https://login.tailscale.com/a/")
        .ok_or(Error::Offline)?;
    if token.is_empty()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(Error::Offline);
    }
    Ok(url)
}

pub(super) struct Native<'a> {
    budget: &'a Budget<'a>,
    login: &'a dyn Fn(&str),
    ctx: *mut c_void,
    peer: Option<SocketAddrV4>,
    name: [u8; 254],
}

impl<'a> Native<'a> {
    pub(super) fn new(budget: &'a Budget<'a>, login: &'a dyn Fn(&str)) -> Self {
        Self {
            budget,
            login,
            ctx: ptr::null_mut(),
            peer: None,
            name: [0; 254],
        }
    }

    fn wait(&self) -> Result<()> {
        self.budget.check()?;
        std::thread::sleep(Duration::from_millis(20));
        self.budget.check()
    }

    fn enroll(&self) -> Result<()> {
        let mut shown = [0; URL_CAP];
        let mut approval_started = false;
        let result = (|| loop {
            self.budget.check()?;
            let mut bytes = [0xffu8; URL_CAP];
            // SAFETY: The context is live, and the bounded output buffer
            // remains writable for the entire synchronous poll.
            let status =
                unsafe { sinopia_ml_poll(self.ctx, bytes.as_mut_ptr().cast(), bytes.len()) };
            self.budget.check()?;
            match status {
                0 => (),
                1 => {
                    let url = login_url(&bytes)?;
                    if !approval_started {
                        println!("X4 tailnet approval");
                        self.budget.deadline.set(Instant::now() + APPROVAL);
                        approval_started = true;
                    }
                    // Repeated or rotated URLs cannot extend approval time.
                    let n = url.len() + 1;
                    if shown[..n] != bytes[..n] {
                        shown[..n].copy_from_slice(&bytes[..n]);
                        (self.login)(url);
                    }
                }
                2 => return Ok(()),
                _ => return Err(Error::Offline),
            }
            self.wait()?;
        })();
        if shown[0] != 0 {
            (self.login)("");
        }
        result
    }

    pub(super) fn resolve<'out>(
        &mut self,
        query: &str,
        out: &'out mut [u8; 254],
    ) -> Result<(std::net::Ipv4Addr, &'out str)> {
        self.sign_in(query)?;
        self.lookup(out)
    }

    pub(super) fn sign_in(&mut self, query: &str) -> Result<()> {
        self.budget.check()?;
        if !self.ctx.is_null() || query.len() >= self.name.len() || query.contains('\0') {
            return Err(Error::Offline);
        }
        self.budget
            .stage
            .set(super::Stage::Tailnet(Outcome::TailnetLogin));
        self.name[..query.len()].copy_from_slice(query.as_bytes());
        self.name[query.len()] = 0;
        // SAFETY: The bridge copies the NUL-terminated query before returning.
        self.ctx = unsafe { sinopia_ml_open(self.name.as_ptr().cast()) };
        if self.ctx.is_null() {
            // SAFETY: The same exclusive worker made the preceding open.
            if unsafe { sinopia_ml_storage_failed() } != 0 {
                self.budget
                    .stage
                    .set(super::Stage::Tailnet(Outcome::Identity));
                println!("X4 tailnet storage-failed");
            } else {
                println!("X4 tailnet start-failed");
            }
            return Err(Error::Offline);
        }
        println!("X4 tailnet started");
        self.enroll()?;
        println!("X4 tailnet enrolled");
        self.budget.check()?;
        self.budget.deadline.set(Instant::now() + Budget::OPERATION);
        Ok(())
    }

    pub(super) fn lookup<'out>(
        &self,
        out: &'out mut [u8; 254],
    ) -> Result<(std::net::Ipv4Addr, &'out str)> {
        self.budget.check()?;
        if self.ctx.is_null() || self.peer.is_some() {
            return Err(Error::Offline);
        }
        self.budget.stage.set(super::Stage::Peer);
        // SAFETY: Live context and exclusively borrowed fixed-size output.
        let ip = unsafe { sinopia_ml_resolve(self.ctx, out.as_mut_ptr().cast(), out.len()) };
        if ip == 0 {
            return Err(Error::Offline);
        }
        println!("X4 tailnet peer-found");
        let name = CStr::from_bytes_until_nul(out)
            .ok()
            .and_then(|s| s.to_str().ok())
            .ok_or(Error::Offline)?;
        Ok((ip.into(), name))
    }

    pub(super) fn disconnect(&mut self) -> Result<()> {
        self.peer = None;
        // SAFETY: The worker still owns this context. Drop only the TLS
        // connection, including a partially completed handshake.
        if self.ctx.is_null() || unsafe { sinopia_ml_disconnect(self.ctx) } != 0 {
            println!("X4 sync tls-stop-failed");
            self.budget
                .stage
                .set(super::Stage::Tailnet(Outcome::Disconnect));
            return Err(Error::Offline);
        }
        Ok(())
    }

    fn transfer(&self, len: usize, mut poll: impl FnMut() -> c_int) -> Result<usize> {
        loop {
            self.budget.check()?;
            if self.verified_peer().is_none() {
                return Err(Error::Offline);
            }
            let n = usize::try_from(poll()).map_err(|_| Error::Offline)?;
            if n > len {
                return Err(Error::Offline);
            }
            if n != 0 {
                return Ok(n);
            }
            self.wait()?;
        }
    }
}

impl Provider for Native<'_> {
    fn connect(&mut self, peer: SocketAddrV4, name: &str, budget: &Budget<'_>) -> Result<()> {
        budget.check()?;
        if self.ctx.is_null() || name.len() >= self.name.len() || name.contains('\0') {
            return Err(Error::Offline);
        }
        self.name[..name.len()].copy_from_slice(name.as_bytes());
        self.name[name.len()] = 0;
        let address = u32::from(*peer.ip());
        loop {
            budget.check()?;
            // SAFETY: Live context, same peer reserved at open, NUL-terminated
            // original DNS name for SNI and certificate verification only.
            match unsafe {
                sinopia_ml_connect(self.ctx, address, peer.port(), self.name.as_ptr().cast())
            } {
                0 => self.wait()?,
                1 => {
                    self.peer = Some(peer);
                    budget.stage.set(super::Stage::Tailnet(Outcome::Transfer));
                    return budget.check();
                }
                code @ (-2 | -3) => {
                    let reason = if code == -3 {
                        Outcome::Certificate
                    } else {
                        Outcome::SecureConnection
                    };
                    budget.stage.set(super::Stage::Tailnet(reason));
                    return Err(Error::Offline);
                }
                _ => return Err(Error::Offline),
            }
        }
    }

    fn verified_peer(&self) -> Option<(SocketAddrV4, &str)> {
        let peer = self.peer?;
        // SAFETY: A peer is present only after connect and before close.
        if unsafe { sinopia_ml_verified(self.ctx) } != 1 {
            return None;
        }
        let name = CStr::from_bytes_until_nul(&self.name).ok()?.to_str().ok()?;
        Some((peer, name))
    }

    fn close(&mut self) -> Result<()> {
        self.peer = None;
        let ctx = std::mem::replace(&mut self.ctx, ptr::null_mut());
        // SAFETY: Release exactly once, even after partial enrollment or
        // connect. A timed-out context must never be reused or closed twice.
        if !ctx.is_null() && unsafe { sinopia_ml_close(ctx) } != 0 {
            return Err(Error::Offline);
        }
        if !ctx.is_null() {
            println!("X4 tailnet released");
        }
        Ok(())
    }
}

impl Drop for Native<'_> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

impl Stream for Native<'_> {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        // SAFETY: transfer requires a live verified context before every
        // call. The bridge borrows at most bytes.len() for each call.
        self.transfer(bytes.len(), || unsafe {
            sinopia_ml_write(self.ctx, bytes.as_ptr(), bytes.len())
        })
    }

    fn read(&mut self, bytes: &mut [u8]) -> Result<usize> {
        // SAFETY: As above, with an exclusively borrowed output buffer.
        self.transfer(bytes.len(), || unsafe {
            sinopia_ml_read(self.ctx, bytes.as_mut_ptr(), bytes.len())
        })
    }
}
