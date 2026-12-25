#pragma once

// The worker owns one tunnel and at most one TLS connection. The map's
// selected FQDN is immutable once the coordinator publishes its address.
typedef struct {
    microlink_t *ml;
    uint32_t peer, local;
    uint16_t port;
    esp_tls_t *tls;
    struct ifreq iface;
    struct netif *vpn;
    bool requested, bound, verified, failed, close_failed;
} session_t;

int sinopia_ml_disconnect(void *ctx);

// Pin the port before even a pending WireGuard handshake. Neither a
// subsequent asynchronous step nor a fresh TLS connection may change it.
static inline bool endpoint(session_t *s, uint32_t selected, const char *fqdn,
                            uint32_t peer, uint16_t port, const char *name) {
    if (s->failed || s->verified || !peer || peer != s->peer || peer != selected
        || !port || (s->port && s->port != port) || !name || !*name || strcasecmp(name, fqdn)) {
        s->failed = true;
        return false;
    }
    s->port = port;
    return true;
}

// Called only after select_route has checked the live interface and index.
static inline bool bind_route(session_t *s, struct netif *vpn, uint32_t local,
                              const struct ifreq *iface) {
    if (s->vpn && (s->vpn != vpn || s->local != local ||
                   strcmp(s->iface.ifr_name, iface->ifr_name))) return false;
    s->vpn = vpn;
    s->local = local;
    s->iface = *iface;
    return true;
}

static inline int release_tls(session_t *s) {
    if (!s) return -1;
    esp_tls_t *tls = s->tls;
    // Clear access before destroying, including on cancellation or a failed
    // handshake. IDF 5.5.5 frees the object even when socket close fails.
    s->verified = false;
    s->bound = false;
    s->tls = NULL;
    if (tls && esp_tls_conn_destroy(tls) != 0) {
        s->close_failed = true;
        s->failed = true;
    }
    return s->close_failed ? -1 : 0;
}
