use super::{Budget, Duration, Error, Result, http::Stream, sys, thread, wait};
use std::{
    ffi::{CStr, CString},
    net::Ipv4Addr,
};

pub(super) struct Socket<'a> {
    handle: *mut sys::esp_tls_t,
    budget: &'a Budget<'a>,
}

impl<'a> Socket<'a> {
    pub(super) fn connect(
        address: Ipv4Addr,
        host: &CStr,
        port: u16,
        budget: &'a Budget<'a>,
    ) -> Result<Self> {
        let numeric = CString::new(address.to_string()).map_err(|_| Error::Offline)?;
        // SAFETY: This socket exclusively owns the returned context.
        let handle = unsafe { sys::esp_tls_init() };
        if handle.is_null() {
            return Err(Error::Offline);
        }
        let socket = Self { handle, budget };
        // ESP-TLS passes common_name to mbedtls_ssl_set_hostname for both
        // certificate verification and SNI. Connect to the resolved address
        // so getaddrinfo inside ESP-TLS cannot start a second DNS wait.
        let config = sys::esp_tls_cfg_t {
            non_block: true,
            timeout_ms: 250,
            addr_family: sys::esp_tls_addr_family_ESP_TLS_AF_INET,
            common_name: host.as_ptr(),
            skip_common_name: false,
            crt_bundle_attach: Some(sys::esp_crt_bundle_attach),
            ..Default::default()
        };
        wait(budget, 10, || {
            // SAFETY: Both C strings and configuration outlive the handshake.
            let rc = unsafe {
                sys::esp_tls_conn_new_async(
                    numeric.as_ptr(),
                    numeric.as_bytes().len() as _,
                    port.into(),
                    &config,
                    handle,
                )
            };
            match rc {
                1 => Ok(true),
                0 => Ok(false),
                _ => Err(Error::Offline),
            }
        })?;
        Ok(socket)
    }

    pub(super) fn close(&mut self) -> Result<()> {
        let handle = std::mem::replace(&mut self.handle, std::ptr::null_mut());
        if handle.is_null() {
            return Ok(());
        }
        // SAFETY: Sole owner. The SDK consumes the context even if closing
        // the underlying socket fails, including after partial connect.
        if unsafe { sys::esp_tls_conn_destroy(handle) } != 0 {
            println!("X4 sync tls-stop-failed");
            return Err(Error::Offline);
        }
        println!("X4 sync tls-released");
        Ok(())
    }

    fn io(&self, mut operation: impl FnMut() -> isize) -> Result<usize> {
        loop {
            self.budget.check()?;
            let result = operation();
            self.budget.check()?;
            match result as i32 {
                sys::ESP_TLS_ERR_SSL_WANT_READ | sys::ESP_TLS_ERR_SSL_WANT_WRITE => {
                    thread::sleep(Duration::from_millis(10))
                }
                n if n > 0 => return Ok(n as usize),
                _ => return Err(Error::Offline),
            }
        }
    }
}

impl Stream for Socket<'_> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        // SAFETY: Retry with the identical slice until progress or failure.
        self.io(|| unsafe {
            sys::esp_tls_conn_write(self.handle, data.as_ptr().cast(), data.len())
        })
    }

    fn read(&mut self, data: &mut [u8]) -> Result<usize> {
        // SAFETY: The buffer is exclusively borrowed for each read.
        self.io(|| unsafe {
            sys::esp_tls_conn_read(self.handle, data.as_mut_ptr().cast(), data.len())
        })
    }
}

impl Drop for Socket<'_> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
