// Offline ESP32-S3 link and route check. No enrollment or radio startup.
#include "microlink_internal.h"
#include "esp_crt_bundle.h"
#include "esp_idf_version.h"
#include "esp_heap_caps.h"
#include "esp_event.h"
#include "esp_netif.h"
#include "esp_tls.h"
#include "lwip/netif.h"
#include "lwip/sockets.h"
#include "lwip/tcpip.h"
#include <stdio.h>
#include <string.h>

#if ESP_IDF_VERSION != ESP_IDF_VERSION_VAL(5, 5, 5)
#error "Review ESP-TLS binding and lwIP index semantics before changing SDKs"
#endif
#if !CONFIG_ML_DERP_VERIFY_CERT || !CONFIG_ML_PACKET_FILTER_ENFORCE || !CONFIG_MBEDTLS_HAVE_TIME_DATE
#error "Require relay verification, packet filters and certificate dates"
#endif
#if CONFIG_ML_ENABLE_CONFIG_HTTPD || CONFIG_ML_SUBNET_ROUTER || CONFIG_ML_ENABLE_CELLULAR
#error "Unexpected network services in the probe"
#endif

// Use the actual interface supplied by the pinned provider. ESP-TLS
// binds by name, but lwIP stores the index in the TCP control block.
// Refuse an ambiguous index even when the interface names differ.
static bool route(struct netif *list, struct netif *vpn, uint32_t local,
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

// Link-test the actual asynchronous connection boundary. Caller owns
// the live provider and TLS context, checks the pin, budget and expiry,
// and must keep the selected interface stable for the whole exchange.
// This is deliberately unreachable from app_main and reader firmware.
struct snapshot {
    microlink_t *ml;
    struct ifreq iface;
    bool valid;
};

static void snapshot_route(void *arg) {
    struct snapshot *s = arg;
    s->valid = route(netif_list, s->ml->wg_netif, microlink_get_vpn_ip(s->ml), &s->iface);
}

int sinopia_peer_step(microlink_t *ml, uint32_t peer, uint16_t port,
                      const char *name, esp_tls_t *tls) {
    if (!ml || !tls || !port || !name || !*name || (peer >> 22) != (0x64400000u >> 22)
        || peer == microlink_get_vpn_ip(ml) || !microlink_is_connected(ml)
        || !ml_wg_mgr_peer_is_up(ml, peer)) return -1;
    struct snapshot state = {.ml = ml};
    if (tcpip_callback_wait(snapshot_route, &state) != ERR_OK || !state.valid) return -1;
    esp_tls_cfg_t config = tls_config(&state.iface, name);
    return connect_step(peer, port, &config, tls);
}

static bool check(void) {
    struct netif vpn = {.name = {'w', 'g'}, .num = 2, .flags = NETIF_FLAG_UP | NETIF_FLAG_LINK_UP};
    struct netif station = {.next = &vpn, .num = 1};
    const uint32_t local = 0x64400001u;
    ip_addr_set_ip4_u32_val(vpn.ip_addr, lwip_htonl(local));
    struct ifreq iface;
    if (!route(&station, &vpn, local, &iface) || strcmp(iface.ifr_name, "wg2")) return false;
    esp_tls_cfg_t config = tls_config(&iface, "reader.example.ts.net");
    if (config.if_name != &iface || config.skip_common_name || config.is_plain_tcp
        || !config.crt_bundle_attach || strcmp(config.common_name, "reader.example.ts.net")) return false;
    station.num = vpn.num;
    if (route(&station, &vpn, local, &iface) || iface.ifr_name[0]) return false;
    station.num = 1;
    if (route(NULL, &vpn, local, &iface) || route(&station, &vpn, local + 1, &iface)
        || route(&station, NULL, local, &iface)) return false;
    vpn.flags = NETIF_FLAG_UP;
    if (route(&station, &vpn, local, &iface)) return false;
    vpn.flags |= NETIF_FLAG_LINK_UP;
    vpn.name[0] = 's';
    return !route(&station, &vpn, local, &iface);
}

// Exercise the SDK's real socket option without sending a packet. The
// temporary interface has no driver, no gateway and no output function.
struct fixture {
    struct netif vpn;
    struct ifreq iface;
    bool added;
    bool valid;
};

static err_t configure(struct netif *vpn) {
    memcpy(vpn->name, "wg", 2);
    return ERR_OK;
}

static void attach(void *arg) {
    struct fixture *f = arg;
    ip4_addr_t local, mask;
    IP4_ADDR(&local, 100, 64, 0, 1);
    IP4_ADDR(&mask, 255, 192, 0, 0);
    f->added = netif_add(&f->vpn, &local, &mask, NULL, NULL, configure, tcpip_input) != NULL;
    if (!f->added) return;
    netif_set_up(&f->vpn);
    netif_set_link_up(&f->vpn);
    f->valid = route(netif_list, &f->vpn, 0x64400001u, &f->iface);
}

static void detach(void *arg) {
    netif_remove(arg);
}

static bool bind_check(void) {
    static struct fixture f;
    if (esp_netif_init() != ESP_OK || tcpip_callback_wait(attach, &f) != ERR_OK
        || !f.added) return false;
    int fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    bool bound = fd >= 0 && f.valid &&
        setsockopt(fd, SOL_SOCKET, SO_BINDTODEVICE, &f.iface, sizeof(f.iface)) == 0;
    if (fd >= 0) close(fd);
    if (tcpip_callback_wait(detach, &f.vpn) != ERR_OK || !bound) return false;
    fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (fd < 0) return false;
    int rc = setsockopt(fd, SOL_SOCKET, SO_BINDTODEVICE, &f.iface, sizeof(f.iface));
    close(fd);
    return rc != 0;
}

#include "local_tls.h"

static void sample(const char *phase) {
    unsigned internal = MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT;
    printf("PROBE %s internal=%u largest=%u psram=%u\n", phase,
           (unsigned)heap_caps_get_free_size(internal),
           (unsigned)heap_caps_get_largest_free_block(internal),
           (unsigned)heap_caps_get_free_size(MALLOC_CAP_SPIRAM));
}

// Disposable QEMU only. No NVS initialization, auth key, Wi-Fi driver or
// uplink. Exercise cancellation while waiting for connectivity.
static bool offline_cycle(void) {
    microlink_config_t cfg = {.device_name = "sinopia-qemu", .max_peers = 4};
    sample("before");
    microlink_t *ml = microlink_init(&cfg);
    if (!ml) return false;
    sample("allocated");
    bool started = microlink_start(ml) == ESP_OK;
    vTaskDelay(pdMS_TO_TICKS(200));
    sample("waiting");
    bool offline = !microlink_is_connected(ml);
    if (microlink_stop(ml) != ESP_OK) return false;
    microlink_destroy(ml);
    vTaskDelay(pdMS_TO_TICKS(100));
    sample("released");
    return started && offline;
}

void app_main(void) {
    bool ok = check() && bind_check() && esp_event_loop_create_default() == ESP_OK;
    for (int i = 0; ok && i < 10; ++i) ok = offline_cycle();
    if (ok) ok = tls_check();
    puts(ok ? "SINOPIA ROUTE PASS" : "SINOPIA ROUTE FAIL");
}
