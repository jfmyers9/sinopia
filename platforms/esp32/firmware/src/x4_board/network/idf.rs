//! ESP-IDF 5.5.5. The default event loop and radio belong exclusively to
//! this operation. IDF keeps its process-wide lwIP task after first use.
use super::{Budget, Error, Result};
#[cfg(not(feature = "x4-tailnet"))]
use super::{Response, Target, http};
use esp_idf_sys as sys;
use std::{
    net::{Ipv4Addr, UdpSocket},
    sync::Mutex,
    thread,
    time::{Duration, Instant, SystemTime},
};

#[cfg(not(feature = "x4-tailnet"))]
use std::ffi::CString;
mod clock;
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

/// Run inside the exclusive station operation, only for an explicit HTTPS
/// request. Neither discovery nor an association check should start NTP.
pub(super) fn ensure_clock(budget: &Budget<'_>) -> Result<()> {
    let mut sampled = false;
    clock::ensure(
        budget,
        SystemTime::now,
        |name, window| {
            let address = dns::resolve(name, window)?;
            crate::memory::checkpoint("sync-clock-resolved");
            Ok(address)
        },
        |address| {
            // Numeric, connected UDP filters replies by address and port.
            // Nothing outlives this sample, including on cancellation.
            let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(|_| Error::Offline)?;
            socket.set_nonblocking(true).map_err(|_| Error::Offline)?;
            socket.connect((address, 123)).map_err(|_| Error::Offline)?;
            let mut nonce = [0; 8];
            // SAFETY: The radio is associated and this slice is writable for
            // the synchronous hardware RNG call.
            unsafe { sys::esp_fill_random(nonce.as_mut_ptr().cast(), nonce.len()) };
            Ok((socket, nonce))
        },
        |seconds| {
            set_time(seconds)?;
            sampled = true;
            Ok(())
        },
    )?;
    if sampled {
        NETWORK_TIME.store(true, std::sync::atomic::Ordering::Release);
    }
    crate::memory::checkpoint("sync-clock-ready");
    Ok(())
}

pub(super) fn set_time(seconds: u32) -> Result<()> {
    let time = sys::timeval {
        tv_sec: seconds.into(),
        tv_usec: 0,
    };
    // SAFETY: IDF copies the supplied time synchronously. No timezone.
    if unsafe { sys::settimeofday(&time, std::ptr::null()) } != 0 {
        return Err(Error::Offline);
    }
    Ok(())
}

// The worker never touches I2C. Signal only after both network replies
// and the system clock readback passed. Read fresh UTC when the UI polls.
static NETWORK_TIME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) fn take_network_time() -> Option<u32> {
    if !NETWORK_TIME.swap(false, std::sync::atomic::Ordering::AcqRel) {
        return None;
    }
    let now = SystemTime::now();
    if !super::valid_clock(now) {
        return None;
    }
    now.duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs()
        .try_into()
        .ok()
}

pub(super) fn profile_device() -> Option<[u8; 6]> {
    let mut id = [0; 6];
    // SAFETY: IDF reads the factory address into exactly six writable bytes.
    ok(unsafe { sys::esp_efuse_mac_get_default(id.as_mut_ptr()) }).ok()?;
    (id != [0; 6] && id != [255; 6]).then_some(id)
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
        || {
            let result = operation();
            if result.is_err() {
                let mut ap = sys::wifi_ap_record_t::default();
                // SAFETY: Station is still live. Only report the status of
                // the synchronous query, never the AP record or addresses.
                if unsafe { sys::esp_wifi_sta_get_ap_info(&mut ap) } == sys::ESP_OK {
                    println!("X4 link associated");
                } else {
                    println!("X4 link unavailable");
                }
            }
            result
        },
    );
    crate::memory::checkpoint("sync-released");
    result
}

#[cfg(not(feature = "x4-tailnet"))]
pub(super) fn send(target: &Target<'_>, budget: &Budget<'_>) -> Result<Response> {
    let host = CString::new(target.host).map_err(|_| Error::Offline)?;
    let address = dns::resolve(&host, budget)?;
    let mut socket = tls::Socket::connect(address, &host, target.port, budget)?;
    crate::memory::checkpoint("sync-connected");
    let response = http::exchange(&mut socket, target, budget);
    crate::memory::checkpoint("sync-response");
    response
}

#[cfg(feature = "x4-tailnet")]
pub(super) fn forget_tailnet() -> bool {
    let Ok(_guard) = EXCLUSIVE.try_lock() else {
        return false;
    };
    super::native::forget()
}
