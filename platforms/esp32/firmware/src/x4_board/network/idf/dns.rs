//! Ask lwIP for one IPv4 address on the TCP/IP task. A late callback
//! carries only an opaque generation, never a borrowed Rust pointer.
use super::{Budget, Error, Result, ok, sys, wait};
use std::{
    ffi::{CStr, c_char, c_void},
    net::Ipv4Addr,
    sync::Mutex,
};

static ANSWER: Mutex<(usize, Option<u32>)> = Mutex::new((0, None));

struct Query<'a> {
    name: &'a CStr,
    token: usize,
}

unsafe extern "C" fn found(_: *const c_char, address: *const sys::ip_addr_t, token: *mut c_void) {
    if let Ok(mut reply) = ANSWER.lock()
        && reply.0 == token as usize
    {
        // SAFETY: lwIP supplies null for failure or a live IPv4 record
        // for the duration of this IPv4-only resolver callback.
        reply.1 = Some(if address.is_null() {
            0
        } else {
            unsafe { (*address).u_addr.ip4.addr }
        });
    }
}

unsafe extern "C" fn lookup(context: *mut c_void) -> sys::esp_err_t {
    // SAFETY: esp_netif_tcpip_exec is synchronous. lwIP copies the hostname
    // and keeps only the generation number after this function returns.
    unsafe {
        let query = &*context.cast::<Query<'_>>();
        let mut ip = sys::ip_addr_t::default();
        let token = query.token as *mut c_void;
        let status = sys::dns_gethostbyname_addrtype(
            query.name.as_ptr(),
            &mut ip,
            Some(found),
            token,
            sys::LWIP_DNS_ADDRTYPE_IPV4 as _,
        );
        // Xtensa GCC can return ERR_INPROGRESS (-5) as 0x000000fb.
        // LLVM assumes the register is sign-extended even with an explicit
        // cast. Reload the live err_t byte to force sign extension.
        match i32::from(std::ptr::read_volatile(&status)) {
            sys::err_enum_t_ERR_OK => found(query.name.as_ptr(), &ip, token),
            sys::err_enum_t_ERR_INPROGRESS => (),
            _ => return sys::ESP_FAIL,
        }
    }
    sys::ESP_OK
}

pub(super) fn resolve(name: &CStr, budget: &Budget<'_>) -> Result<Ipv4Addr> {
    budget.check()?;
    let token = {
        let mut reply = ANSWER.lock().map_err(|_| Error::Offline)?;
        *reply = (reply.0.checked_add(1).ok_or(Error::Offline)?, None);
        reply.0
    };
    let mut query = Query { name, token };
    // SAFETY: The stack context remains live until lookup returns.
    ok(unsafe { sys::esp_netif_tcpip_exec(Some(lookup), (&raw mut query).cast()) })?;
    let mut result = None;
    wait(budget, 6, || {
        result = ANSWER.lock().map_err(|_| Error::Offline)?.1;
        Ok(result.is_some())
    })?;
    let raw = result.filter(|&v| v != 0).ok_or(Error::Offline)?;
    Ok(Ipv4Addr::from(raw.to_ne_bytes()))
}
