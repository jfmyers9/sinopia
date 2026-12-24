#pragma once

// Use the actual interface supplied by the pinned provider. ESP-TLS
// binds by name, but lwIP stores the index in the TCP control block.
// Refuse an ambiguous index even when the interface names differ.
static bool select_route(struct netif *list, struct netif *vpn, uint32_t local,
                  struct ifreq *out) {
    memset(out, 0, sizeof(*out));
    if (!vpn || (local >> 22) != (0x64400000u >> 22)) return false;
    struct netif *found = list;
    while (found && found != vpn) found = found->next;
    if (!found || !netif_get_index(vpn) || memcmp(vpn->name, "wg", 2)
        || !netif_is_up(vpn) || !netif_is_link_up(vpn)
        || lwip_ntohl(ip4_addr_get_u32(netif_ip4_addr(vpn))) != local) return false;
    for (struct netif *n = list; n; n = n->next) {
        if (n != vpn && netif_get_index(n) == netif_get_index(vpn)) return false;
    }
    int size = snprintf(out->ifr_name, sizeof(out->ifr_name), "wg%u", (unsigned)vpn->num);
    return size > 0 && size < sizeof(out->ifr_name);
}

static esp_tls_cfg_t tls_config(struct ifreq *iface, const char *name) {
    return (esp_tls_cfg_t){
        .if_name = iface, .common_name = name, .crt_bundle_attach = esp_crt_bundle_attach,
        .addr_family = ESP_TLS_AF_INET, .non_block = true, .timeout_ms = 250,
    };
}

static int connect_step(uint32_t peer, uint16_t port, const esp_tls_cfg_t *config, esp_tls_t *tls) {
    char address[16];
    microlink_ip_to_str(peer, address);
    return esp_tls_conn_new_async(address, strlen(address), port, config, tls);
}


// The coordinator clears the URL after approval, before it has received
// the peer map. That interval is still pending, never a verified session.
static int login_step(microlink_t *ml, char *url, size_t cap) {
    *url = 0;
    switch (microlink_get_state(ml)) {
        case ML_STATE_CONNECTED: return 2;
        case ML_STATE_NEEDS_LOGIN: {
            esp_err_t rc = microlink_get_auth_url(ml, url, cap);
            if (rc == ESP_ERR_NOT_FOUND) return 0;
            return rc == ESP_OK ? 1 : -1;
        }
        case ML_STATE_ERROR:
        case ML_STATE_AUTH_FAILED: return -1;
        default: return 0;
    }
}
