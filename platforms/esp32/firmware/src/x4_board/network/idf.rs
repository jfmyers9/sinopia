//! ESP-IDF 5.5.5. The default event loop and radio belong exclusively to
//! this operation. IDF keeps its process-wide lwIP task after first use.
use super::{Budget, Error, Result};
#[cfg(not(feature = "x4-tailnet"))]
use super::{Response, Target, http};
use esp_idf_sys as sys;
use std::{
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

#[cfg(not(feature = "x4-tailnet"))]
use std::ffi::CString;
#[cfg(not(feature = "x4-tailnet"))]
mod dns;
mod station;
#[cfg(not(feature = "x4-tailnet"))]
mod tls;

// Missing certificate date support must fail the build, never downgrade TLS.
const _: () = assert!(sys::CONFIG_MBEDTLS_HAVE_TIME_DATE == 1);
static EXCLUSIVE: Mutex<()> = Mutex::new(());

fn ok(code: sys::esp_err_t) -> Result<()> {
    if code == sys::ESP_OK {
        Ok(())
    } else {
        Err(Error::Offline)
    }
}

fn wait(budget: &Budget<'_>, seconds: u64, mut poll: impl FnMut() -> Result<bool>) -> Result<()> {
    let start = Instant::now();
    loop {
        budget.check()?;
        if start.elapsed() >= Duration::from_secs(seconds) {
            return Err(Error::Timeout);
        }
        if poll()? {
            return budget.check();
        }
        thread::sleep(Duration::from_millis(20));
    }
}

pub(super) fn scan(budget: &Budget<'_>) -> Result<super::Networks> {
    let _guard = EXCLUSIVE.try_lock().map_err(|_| Error::Offline)?;
    super::with_scanner(&mut station::Station::default(), budget)
}

pub(super) fn run<T>(
    ssid: &str,
    password: &str,
    budget: &Budget<'_>,
    operation: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let _guard = EXCLUSIVE.try_lock().map_err(|_| Error::Offline)?;
    crate::memory::checkpoint("sync-before");
    let result = super::with_station(
        &mut station::Station::default(),
        ssid,
        password,
        budget,
        operation,
    );
    crate::memory::checkpoint("sync-released");
    result
}

#[cfg(not(feature = "x4-tailnet"))]
pub(super) fn get(target: &Target<'_>, budget: &Budget<'_>) -> Result<Response> {
    let host = CString::new(target.host).map_err(|_| Error::Offline)?;
    let address = dns::resolve(&host, budget)?;
    let mut socket = tls::Socket::connect(address, &host, target.port, budget)?;
    crate::memory::checkpoint("sync-connected");
    let response = http::exchange(&mut socket, target, budget);
    crate::memory::checkpoint("sync-response");
    response
}
