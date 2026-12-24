// One owner, the Rust review worker. No station socket, DNS lookup of
// the BookOrbit name, auth key, NVS initialization or retry on the LAN.
#include "microlink_internal.h"
#include "esp_crt_bundle.h"
#include "esp_idf_version.h"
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

typedef struct {
    microlink_t *ml;
    uint32_t peer;
    esp_tls_t *tls;
    struct ifreq iface;
    struct netif *vpn;
    bool requested, bound, verified;
} session_t;

// Worker is serialized by the station guard. A timed-out stop can leave
// tasks exiting. Refuse another client until a clean boot.
static bool quarantine;

int sinopia_ml_close(void *ctx) {
    session_t *s = ctx;
    if (!s) return -1;
    if (s->tls) esp_tls_conn_destroy(s->tls);
    if (s->ml) {
        if (microlink_stop(s->ml) != ESP_OK) quarantine = true;
        // Upstream parks a context if tasks haven't finished.
        microlink_destroy(s->ml);
    }
    free(s);
    return quarantine ? -1 : 0;
}

void *sinopia_ml_open(uint32_t peer) {
    if (quarantine || peer >> 22 != 0x191) return NULL;
    session_t *s = calloc(1, sizeof(*s));
    if (!s) return NULL;
    s->peer = peer;
    microlink_config_t cfg = {
        .device_name = "sinopia-x4", .enable_derp = true,
        .enable_stun = true, .enable_disco = true,
        .max_peers = 4, .priority_peer_ip = peer,
    };
    s->ml = microlink_init(&cfg);
    if (!s->ml || microlink_start(s->ml) != ESP_OK) {
        sinopia_ml_close(s);
        return NULL;
    }
    return s;
}

int sinopia_ml_poll(void *ctx, char *url, size_t cap) {
    session_t *s = ctx;
    if (!s || !url || !cap) return -1;
    *url = 0;
    switch (microlink_get_state(s->ml)) {
        case ML_STATE_CONNECTED: return 2;
        case ML_STATE_NEEDS_LOGIN:
            return microlink_get_auth_url(s->ml, url, cap) == ESP_OK ? 1 : -1;
        case ML_STATE_ERROR:
        case ML_STATE_AUTH_FAILED: return -1;
        default: return 0;
    }
}

// Called synchronously on the TCP/IP task. Reject ambiguous indices and
// any replacement of the interface after the initial bind.
static void snapshot(void *ctx) {
    session_t *s = ctx;
    s->bound = false;
    struct netif *vpn = s->ml->wg_netif;
    struct netif *n = netif_list;
    while (n && n != vpn) n = n->next;
    uint32_t local = microlink_get_vpn_ip(s->ml);
    if (!n || !netif_get_index(n) || local >> 22 != 0x191 || local == s->peer
        || memcmp(n->name, "wg", 2) || !netif_is_up(n) || !netif_is_link_up(n)
        || lwip_ntohl(ip4_addr_get_u32(netif_ip4_addr(n))) != local) return;
    for (n = netif_list; n; n = n->next)
        if (n != vpn && netif_get_index(n) == netif_get_index(vpn)) return;
    char name[sizeof(s->iface.ifr_name)];
    int len = snprintf(name, sizeof(name), "wg%u", (unsigned)vpn->num);
    if (len <= 0 || len >= sizeof(name)) return;
    if (s->vpn && (s->vpn != vpn || strcmp(s->iface.ifr_name, name))) return;
    s->vpn = vpn;
    memcpy(s->iface.ifr_name, name, len + 1);
    s->bound = true;
}

static bool route(session_t *s) {
    return microlink_is_connected(s->ml) && ml_wg_mgr_peer_is_up(s->ml, s->peer)
        && tcpip_callback_wait(snapshot, s) == ERR_OK && s->bound;
}

int sinopia_ml_connect(void *ctx, uint32_t peer, uint16_t port, const char *name) {
    session_t *s = ctx;
    if (!s || peer != s->peer || !port || !name || !*name || s->verified
        || !microlink_is_connected(s->ml)) return -1;
    if (!s->requested) {
        if (ml_wg_mgr_post_request(s->ml, ML_PEER_REQ_HANDSHAKE, peer) != ESP_OK) return -1;
        s->requested = true;
    }
    if (!s->tls && !ml_wg_mgr_peer_is_up(s->ml, peer)) return 0;
    if (!route(s)) return -1;
    if (!s->tls && !(s->tls = esp_tls_init())) return -1;
    char address[16];
    microlink_ip_to_str(peer, address);
    esp_tls_cfg_t cfg = {
        .if_name = &s->iface, .common_name = name, .crt_bundle_attach = esp_crt_bundle_attach,
        .addr_family = ESP_TLS_AF_INET, .non_block = true, .timeout_ms = 250,
    };
    int result = esp_tls_conn_new_async(address, strlen(address), port, &cfg, s->tls);
    s->verified = result == 1;
    return result;
}

int sinopia_ml_verified(void *ctx) {
    session_t *s = ctx;
    return s && s->verified && route(s);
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
