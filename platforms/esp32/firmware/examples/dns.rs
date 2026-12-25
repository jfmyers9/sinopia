//! ESP32-S3 QEMU regression for the Xtensa C/Rust lwIP err_t boundary.
//! A host mock cannot exercise the return register on this target.
#[cfg(not(target_os = "espidf"))]
fn main() {
    panic!("Run this probe in ESP32-S3 QEMU");
}

#[cfg(target_os = "espidf")]
fn main() {
    probe::run();
}

#[cfg(target_os = "espidf")]
#[path = "../src/x4_board/network/idf"]
mod probe {
    use esp_idf_sys as sys;
    use std::{
        net::{Ipv4Addr, UdpSocket},
        thread,
        time::{Duration, Instant},
    };
    mod dns;

    #[allow(unexpected_cfgs)]
    mod descriptor {
        esp_idf_sys::esp_app_desc!(true);
    }

    // Supply only the deadline and error adapter used by the resolver.
    #[derive(Debug)]
    enum Error {
        Offline,
    }
    type Result<T> = std::result::Result<T, Error>;
    struct Budget<'a>(&'a Instant);
    impl Budget<'_> {
        fn check(&self) -> Result<()> {
            (Instant::now() < *self.0)
                .then_some(())
                .ok_or(Error::Offline)
        }
    }

    fn ok(code: sys::esp_err_t) -> Result<()> {
        (code == sys::ESP_OK).then_some(()).ok_or(Error::Offline)
    }

    fn wait(budget: &Budget<'_>, _: u64, mut poll: impl FnMut() -> Result<bool>) -> Result<()> {
        while !poll()? {
            budget.check()?;
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    unsafe extern "C" fn loopback(_: *mut core::ffi::c_void) -> sys::esp_err_t {
        let mut ip = sys::ip_addr_t::default();
        ip.u_addr.ip4.addr = u32::from_ne_bytes(Ipv4Addr::LOCALHOST.octets());
        // SAFETY: Executing on lwIP's TCP/IP task. The SDK copies ip.
        unsafe { sys::dns_setserver(0, &ip) };
        sys::ESP_OK
    }

    pub fn run() {
        sys::link_patches();
        // SAFETY: One initialization. The synchronous callback ignores its argument.
        unsafe {
            ok(sys::esp_netif_init()).unwrap();
            ok(sys::esp_netif_tcpip_exec(
                Some(loopback),
                std::ptr::null_mut(),
            ))
            .unwrap();
        }
        let server = UdpSocket::bind((Ipv4Addr::LOCALHOST, 53)).unwrap();
        thread::spawn(move || {
            let mut buf = [0u8; 512];
            let (n, from) = server.recv_from(&mut buf).unwrap();
            // Keep the transaction ID and question. Return one A record with a 60s TTL.
            buf[2..8].copy_from_slice(&[0x81, 0x80, 0, 1, 0, 1]);
            buf[n..n + 16]
                .copy_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, 1]);
            server.send_to(&buf[..n + 16], from).unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        // First answer is asynchronous. The second must hit the cache.
        for _ in 0..2 {
            if dns::resolve(c"clock.test", &Budget(&deadline)).ok()
                != Some(Ipv4Addr::new(192, 0, 2, 1))
            {
                println!("SINOPIA FAIL DNS");
                return;
            }
        }
        println!("SINOPIA PASS DNS pending and cached");
    }
}
