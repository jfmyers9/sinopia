use super::super::Networks;
use super::{Budget, Error, Result, ok, sys, wait};
use std::{
    ptr,
    sync::atomic::{AtomicU8, Ordering},
};

// The station owns the default event loop exclusively until close(). A
// static flag avoids lending stack data to IDF during cancellation.
static SCAN: AtomicU8 = AtomicU8::new(0);
const DONE: i32 = sys::wifi_event_t_WIFI_EVENT_SCAN_DONE as i32;
unsafe extern "C" fn scanned(
    _: *mut core::ffi::c_void,
    _: sys::esp_event_base_t,
    _: i32,
    data: *mut core::ffi::c_void,
) {
    // SAFETY: Only registered for WIFI_EVENT_SCAN_DONE, whose event data
    // is valid for this callback. No SSID, BSSID or credentials are logged.
    let success =
        !data.is_null() && unsafe { (*data.cast::<sys::wifi_event_sta_scan_done_t>()).status == 0 };
    SCAN.store(if success { 1 } else { 2 }, Ordering::Release);
}

// Mirror WIFI_INIT_CONFIG_DEFAULT from the pinned SDK, except no NVS.
fn config() -> sys::wifi_init_config_t {
    sys::wifi_init_config_t {
        osi_funcs: &raw mut sys::g_wifi_osi_funcs,
        // SAFETY: IDF exports this immutable default function table.
        wpa_crypto_funcs: unsafe { sys::g_wifi_default_wpa_crypto_funcs },
        static_rx_buf_num: sys::CONFIG_ESP_WIFI_STATIC_RX_BUFFER_NUM as _,
        dynamic_rx_buf_num: sys::CONFIG_ESP_WIFI_DYNAMIC_RX_BUFFER_NUM as _,
        tx_buf_type: sys::CONFIG_ESP_WIFI_TX_BUFFER_TYPE as _,
        static_tx_buf_num: sys::WIFI_STATIC_TX_BUFFER_NUM as _,
        dynamic_tx_buf_num: sys::WIFI_DYNAMIC_TX_BUFFER_NUM as _,
        rx_mgmt_buf_type: sys::CONFIG_ESP_WIFI_DYNAMIC_RX_MGMT_BUF as _,
        rx_mgmt_buf_num: sys::WIFI_RX_MGMT_BUF_NUM_DEF as _,
        cache_tx_buf_num: sys::WIFI_CACHE_TX_BUFFER_NUM as _,
        csi_enable: sys::WIFI_CSI_ENABLED as _,
        ampdu_rx_enable: sys::WIFI_AMPDU_RX_ENABLED as _,
        ampdu_tx_enable: sys::WIFI_AMPDU_TX_ENABLED as _,
        amsdu_tx_enable: sys::WIFI_AMSDU_TX_ENABLED as _,
        nvs_enable: 0,
        nano_enable: sys::WIFI_NANO_FORMAT_ENABLED as _,
        rx_ba_win: sys::WIFI_DEFAULT_RX_BA_WIN as _,
        wifi_task_core_id: sys::WIFI_TASK_CORE_ID as _,
        beacon_max_len: sys::WIFI_SOFTAP_BEACON_MAX_LEN as _,
        mgmt_sbuf_num: sys::WIFI_MGMT_SBUF_NUM as _,
        feature_caps: sys::WIFI_FEATURE_CAPS as _,
        sta_disconnected_pm: sys::WIFI_STA_DISCONNECTED_PM_ENABLED != 0,
        espnow_max_encrypt_num: sys::CONFIG_ESP_WIFI_ESPNOW_MAX_ENCRYPT_NUM as _,
        tx_hetb_queue_num: sys::WIFI_TX_HETB_QUEUE_NUM as _,
        dump_hesigb_enable: sys::WIFI_DUMP_HESIGB_ENABLED != 0,
        magic: sys::WIFI_INIT_CONFIG_MAGIC as _,
    }
}

#[derive(Default)]
pub(super) struct Station {
    events: bool,
    iface: *mut sys::esp_netif_t,
    initialized: bool,
    started: bool,
    logging: Option<sys::esp_log_level_t>,
}

impl Station {
    fn init(&mut self, budget: &Budget<'_>) -> Result<()> {
        budget.check()?;
        // SAFETY: Exclusive station guard, static IDF config pointers, checked
        // handles. IDF copies the temporary station and driver settings.
        unsafe {
            self.logging = Some(sys::esp_log_level_get(c"wifi".as_ptr()));
            sys::esp_log_level_set(c"wifi".as_ptr(), sys::esp_log_level_t_ESP_LOG_NONE);
            if sys::esp_log_level_get(c"wifi".as_ptr()) != 0 {
                return Err(Error::Offline);
            }
            ok(sys::esp_netif_init())?;
            ok(sys::esp_event_loop_create_default())?;
            self.events = true;
            // Avoid esp_netif_create_default_wifi_sta: it asserts on OOM.
            self.iface = sys::esp_netif_new(&sys::esp_netif_config_t {
                base: &sys::_g_esp_netif_inherent_sta_config,
                stack: sys::_g_esp_netif_netstack_default_wifi_sta,
                driver: ptr::null(),
            });
            if self.iface.is_null() {
                return Err(Error::Offline);
            }
            ok(sys::esp_netif_attach_wifi_station(self.iface))?;
            ok(sys::esp_wifi_set_default_wifi_sta_handlers())?;
            budget.check()?;
            // The 5.5 driver can mask unsupported feature bits in place.
            let mut init = config();
            ok(sys::esp_wifi_init(&raw mut init))?;
            self.initialized = true;
            ok(sys::esp_wifi_set_storage(
                sys::wifi_storage_t_WIFI_STORAGE_RAM,
            ))?;
            ok(sys::esp_wifi_set_mode(sys::wifi_mode_t_WIFI_MODE_STA))?;
        }
        Ok(())
    }
}

impl super::super::Station for Station {
    fn discover(&mut self, budget: &Budget<'_>) -> Result<Networks> {
        self.init(budget)?;
        budget.check()?;
        // SAFETY: The exclusive station guard owns the driver and event
        // loop. The callback has static storage and never blocks. No
        // connection configuration is supplied to a scan-only station.
        unsafe {
            SCAN.store(0, Ordering::Release);
            ok(sys::esp_event_handler_register(
                sys::WIFI_EVENT,
                DONE,
                Some(scanned),
                ptr::null_mut(),
            ))?;
            ok(sys::esp_wifi_start())?;
            self.started = true;
            ok(sys::esp_wifi_scan_start(ptr::null(), false))?;
            let result = wait(budget, 10, || match SCAN.load(Ordering::Acquire) {
                0 => Ok(false),
                1 => Ok(true),
                _ => Err(Error::Offline),
            });
            if let Err(error) = result {
                sys::esp_wifi_scan_stop();
                sys::esp_wifi_clear_ap_list();
                return Err(error);
            }
            // Driver returns strongest first and releases its entire scan
            // list on success. At most 32 AP records on the worker stack.
            let mut records = [sys::wifi_ap_record_t::default(); 32];
            let mut count = records.len() as u16;
            if let Err(err) = ok(sys::esp_wifi_scan_get_ap_records(
                &mut count,
                records.as_mut_ptr(),
            )) {
                sys::esp_wifi_clear_ap_list();
                return Err(err);
            }
            let mut names = Networks::default();
            for ap in records.iter().take(usize::from(count)) {
                budget.check()?;
                if matches!(
                    ap.authmode,
                    sys::wifi_auth_mode_t_WIFI_AUTH_WPA2_PSK
                        | sys::wifi_auth_mode_t_WIFI_AUTH_WPA_WPA2_PSK
                        | sys::wifi_auth_mode_t_WIFI_AUTH_WPA3_PSK
                        | sys::wifi_auth_mode_t_WIFI_AUTH_WPA2_WPA3_PSK
                ) {
                    let end = ap.ssid.iter().position(|b| *b == 0).unwrap_or(32);
                    names.add(&ap.ssid[..end]).map_err(|_| Error::TooLarge)?;
                }
            }
            Ok(names)
        }
    }

    fn start(&mut self, ssid: &str, password: &str, budget: &Budget<'_>) -> Result<()> {
        self.init(budget)?;
        // SAFETY: IDF copies the bounded credentials before returning.
        unsafe {
            let mut sta = sys::wifi_sta_config_t::default();
            sta.ssid[..ssid.len()].copy_from_slice(ssid.as_bytes());
            sta.password[..password.len()].copy_from_slice(password.as_bytes());
            sta.threshold.authmode = sys::wifi_auth_mode_t_WIFI_AUTH_WPA2_PSK;
            sta.pmf_cfg.capable = true;
            sta.sae_pwe_h2e = sys::wifi_sae_pwe_method_t_WPA3_SAE_PWE_BOTH;
            ok(sys::esp_wifi_set_config(
                sys::wifi_interface_t_WIFI_IF_STA,
                &mut sys::wifi_config_t { sta },
            ))?;
            budget.check()?;
            ok(sys::esp_wifi_start())?;
            self.started = true;
            // The explicit operation owns the station until close(). Keep
            // it awake for short DNS/UDP exchanges, then stop it as usual.
            ok(sys::esp_wifi_set_ps(sys::wifi_ps_type_t_WIFI_PS_NONE))?;
            ok(sys::esp_wifi_connect())?;
            wait(budget, 15, || {
                let mut info = sys::esp_netif_ip_info_t::default();
                ok(sys::esp_netif_get_ip_info(self.iface, &mut info))?;
                Ok(sys::esp_netif_is_netif_up(self.iface) && info.ip.addr != 0)
            })?;
            crate::memory::checkpoint("sync-associated");
            Ok(())
        }
    }

    fn close(&mut self) -> Result<()> {
        let mut result = Ok(());
        // SAFETY: No outstanding socket, no application event callbacks.
        // Release only acquired resources, even if an earlier stop failed.
        unsafe {
            if std::mem::take(&mut self.started) {
                sys::esp_wifi_disconnect();
                result = ok(sys::esp_wifi_stop());
            }
            if std::mem::take(&mut self.initialized) {
                result = result.and(ok(sys::esp_wifi_deinit()));
            }
            if !self.iface.is_null() {
                sys::esp_netif_destroy_default_wifi(self.iface.cast());
                self.iface = ptr::null_mut();
            }
            if std::mem::take(&mut self.events) {
                result = result.and(ok(sys::esp_event_loop_delete_default()));
            }
            if let Some(level) = self.logging.take() {
                sys::esp_log_level_set(c"wifi".as_ptr(), level);
            }
        }
        result
    }
}

impl Drop for Station {
    fn drop(&mut self) {
        let _ = super::super::Station::close(self);
    }
}
