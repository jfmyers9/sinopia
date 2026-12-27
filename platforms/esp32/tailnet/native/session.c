// One owner, the Rust review worker. No station socket, DNS lookup of
// the BookOrbit name, auth key or retry on the LAN.
#include "microlink_internal.h"
#include "esp_crt_bundle.h"
#include "esp_idf_version.h"
#include "esp_heap_caps.h"
#include "esp_tls.h"
#include "lwip/netif.h"
#include "lwip/sockets.h"
#include "lwip/tcpip.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if ESP_IDF_VERSION != ESP_IDF_VERSION_VAL(5, 5, 5)
#error "Review ESP-TLS binding and lwIP index semantics"
#endif
#if !CONFIG_ML_DERP_VERIFY_CERT || !CONFIG_ML_PACKET_FILTER_ENFORCE || !CONFIG_MBEDTLS_HAVE_TIME_DATE
#error "Require relay verification, packet filters and certificate dates"
#endif
#if CONFIG_ML_ENABLE_CONFIG_HTTPD || CONFIG_ML_SUBNET_ROUTER || CONFIG_ML_ENABLE_CELLULAR || CONFIG_ML_OTA_ROLLBACK || CONFIG_LOG_DEFAULT_LEVEL
#error "Unexpected network services, logging or OTA"
#endif

#include "route.h"
#include "peer.h"
#include "connection.h"

static selection_t selection;

// Called only by the pinned upstream coordination task during this
// station's lifetime. The returned pointer never outlives the parsed map.
const void *sinopia_ml_map(const void *root) {
    return select_peer(&selection, root);
}

int sinopia_ml_disconnect(void *ctx) {
    return release_tls(ctx);
}

// Worker is serialized by the station guard. A timed-out stop can leave
// tasks exiting. Refuse another client until a clean boot.
static bool quarantine;

extern esp_err_t sinopia_identity_forget(void);
int sinopia_ml_forget(void) {
    return !quarantine && sinopia_identity_forget() == ESP_OK ? 0 : -1;
}

int sinopia_ml_close(void *ctx) {
    session_t *s = ctx;
    if (!s) return -1;
    int status = sinopia_ml_disconnect(s);
    if (s->ml) {
        if (microlink_stop(s->ml) != ESP_OK) quarantine = true;
        // Upstream parks a context if tasks haven't finished.
        microlink_destroy(s->ml);
    }
    free(s);
    return quarantine ? -1 : status;
}

void *sinopia_ml_open(const char *host) {
    // Empty query is enrollment only. select_peer rejects every peer.
    if (quarantine || !host || strlen(host) >= sizeof(selection.query)) return NULL;
    session_t *s = calloc(1, sizeof(*s));
    if (!s) return NULL;
    memset(&selection, 0, sizeof(selection));
    strcpy(selection.query, host);
    microlink_config_t cfg = {
        .device_name = "sinopia-x4", .enable_derp = true,
        .enable_stun = true, .enable_disco = true,
        .max_peers = 4,
    };
    s->ml = microlink_init(&cfg);
    if (!s->ml || microlink_start(s->ml) != ESP_OK) {
        sinopia_ml_close(s);
        return NULL;
    }
    return s;
}

uint32_t sinopia_ml_resolve(void *ctx, char *out, size_t cap) {
    session_t *s = ctx;
    uint32_t ip = selection.address;
    if (!s || s->failed || !out || !ip || (s->peer && s->peer != ip)
        || !microlink_is_connected(s->ml)
        || strlen(selection.fqdn) >= cap) return 0;
    strcpy(out, selection.fqdn);
    s->peer = ip;
    return ip;
}

int sinopia_ml_poll(void *ctx, char *url, size_t cap) {
    session_t *s = ctx;
    if (!s || !url || !cap) return -1;
    return login_step(s->ml, url, cap);
}

// Called synchronously on the TCP/IP task. Reject ambiguous indices and
// any replacement of the interface after the initial bind.
static void snapshot(void *ctx) {
    session_t *s = ctx;
    s->bound = false;
    struct netif *vpn = s->ml->wg_netif;
    uint32_t local = microlink_get_vpn_ip(s->ml);
    struct ifreq iface;
    if (local == s->peer || !select_route(netif_list, vpn, local, &iface)) return;
    s->bound = bind_route(s, vpn, local, &iface);
}

static bool route(session_t *s) {
    if (s->failed) return false;
    if (s->peer && s->peer == selection.address && microlink_is_connected(s->ml)
        && ml_wg_mgr_peer_is_up(s->ml, s->peer)
        && tcpip_callback_wait(snapshot, s) == ERR_OK && s->bound
        && s->peer == selection.address) return true;
    // A stale route invalidates the entire job, even if it comes back.
    s->failed = true;
    return false;
}

int sinopia_ml_connect(void *ctx, uint32_t peer, uint16_t port, const char *name) {
    session_t *s = ctx;
    if (!s || !endpoint(s, selection.address, selection.fqdn, peer, port, name)) return -1;
    if (!microlink_is_connected(s->ml)) {
        s->failed = true;
        return -1;
    }
    if (!s->requested) {
        esp_err_t rc = ml_wg_mgr_post_request(s->ml, ML_PEER_REQ_HANDSHAKE, peer);
        if (rc == ESP_ERR_TIMEOUT) return 0; // Peer map is still filling the queue.
        if (rc != ESP_OK) {
            s->failed = true;
            return -1;
        }
        s->requested = true;
    }
    // Only initial enrollment can wait for a peer. A reconnect must
    // still have the original active tunnel and local route.
    if (!s->vpn && !ml_wg_mgr_peer_is_up(s->ml, peer)) return 0;
    if (!route(s)) {
        puts("X4 tunnel route-failed");
        return -1;
    }
    if (!s->tls) {
        const unsigned caps = MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT;
        printf("X4 tunnel route-ready free=%u largest=%u\n",
               (unsigned)heap_caps_get_free_size(caps),
               (unsigned)heap_caps_get_largest_free_block(caps));
        if (!(s->tls = esp_tls_init())) {
            s->failed = true;
            puts("X4 tunnel tls-allocation-failed");
            return -2;
        }
    }
    esp_tls_cfg_t cfg = tls_config(&s->iface, selection.fqdn);
    int result = connect_step(peer, port, &cfg, s->tls);
    if (result < 0) {
        s->failed = true;
        // Only numeric SDK codes, never names, addresses or certificates.
        esp_tls_error_handle_t error = NULL;
        int detail = 0, flags = 0;
        esp_err_t code = ESP_FAIL;
        if (esp_tls_get_error_handle(s->tls, &error) == ESP_OK && error)
            code = esp_tls_get_and_clear_last_error(error, &detail, &flags);
        printf("X4 tunnel connect-failed code=%d detail=%d flags=%d\n", code, detail, flags);
        return flags ? -3 : -2;
    }
    if (result == 1 && !route(s)) return -1;
    s->verified = result == 1;
    if (s->verified) puts("X4 tunnel tls-ready");
    return result;
}

int sinopia_ml_verified(void *ctx) {
    session_t *s = ctx;
    return s && s->tls && s->verified && route(s);
}

static int transfer(ssize_t n) {
    if (n == ESP_TLS_ERR_SSL_WANT_READ || n == ESP_TLS_ERR_SSL_WANT_WRITE) return 0;
    return n > 0 ? n : -1;
}

int sinopia_ml_write(void *ctx, const uint8_t *bytes, size_t len) {
    session_t *s = ctx;
    if (!sinopia_ml_verified(s)) return -1;
    return transfer(esp_tls_conn_write(s->tls, bytes, len));
}

int sinopia_ml_read(void *ctx, uint8_t *bytes, size_t len) {
    session_t *s = ctx;
    if (!sinopia_ml_verified(s)) return -1;
    return transfer(esp_tls_conn_read(s->tls, bytes, len));
}
