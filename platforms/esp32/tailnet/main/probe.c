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

#include "../native/route.h"

// No provider tasks while simulating the approval/map transition.
static bool login_check(void) {
    microlink_config_t cfg = {.device_name = "sinopia-qemu", .max_peers = 4};
    microlink_t *ml = microlink_init(&cfg);
    if (!ml) return false;
    char url[MICROLINK_AUTH_URL_MAX];
    ml->state = ML_STATE_NEEDS_LOGIN;
    strcpy(ml->auth_url, "https://login.tailscale.com/a/test");
    bool ok = login_step(ml, url, sizeof(url)) == 1 && !strcmp(url, ml->auth_url)
        && login_step(ml, url, 2) == -1;
    ml->auth_url[0] = 0;
    ok = ok && login_step(ml, url, sizeof(url)) == 0 && !url[0];
    ml->state = ML_STATE_AUTH_FAILED;
    ok = ok && login_step(ml, url, sizeof(url)) == -1;
    ml->state = ML_STATE_IDLE;
    microlink_destroy(ml);
    return ok;
}

static bool check(void) {
    struct netif vpn = {.name = {'w', 'g'}, .num = 2, .flags = NETIF_FLAG_UP | NETIF_FLAG_LINK_UP};
    struct netif station = {.next = &vpn, .num = 1};
    const uint32_t local = 0x64400001u;
    ip_addr_set_ip4_u32_val(vpn.ip_addr, lwip_htonl(local));
    struct ifreq iface;
    if (!select_route(&station, &vpn, local, &iface) || strcmp(iface.ifr_name, "wg2")) return false;
    esp_tls_cfg_t config = tls_config(&iface, "reader.example.ts.net");
    if (config.if_name != &iface || config.skip_common_name || config.is_plain_tcp
        || !config.crt_bundle_attach || strcmp(config.common_name, "reader.example.ts.net")) return false;
    station.num = vpn.num;
    if (select_route(&station, &vpn, local, &iface) || iface.ifr_name[0]) return false;
    station.num = 1;
    if (select_route(NULL, &vpn, local, &iface) || select_route(&station, &vpn, local + 1, &iface)
        || select_route(&station, NULL, local, &iface)) return false;
    vpn.flags = NETIF_FLAG_UP;
    if (select_route(&station, &vpn, local, &iface)) return false;
    vpn.flags |= NETIF_FLAG_LINK_UP;
    vpn.name[0] = 's';
    return !select_route(&station, &vpn, local, &iface);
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
    f->valid = select_route(netif_list, &f->vpn, 0x64400001u, &f->iface);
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
#include "peer_test.h"

static void sample(const char *phase) {
    unsigned internal = MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT;
    printf("PROBE %s internal=%u largest=%u psram=%u\n", phase,
           (unsigned)heap_caps_get_free_size(internal),
           (unsigned)heap_caps_get_largest_free_block(internal),
           (unsigned)heap_caps_get_free_size(MALLOC_CAP_SPIRAM));
}

// Disposable QEMU NVS only. No auth key, Wi-Fi driver or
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

#include "identity_test.h"

void app_main(void) {
    bool ok = check() && bind_check() && esp_event_loop_create_default() == ESP_OK;
    if (ok) ok = identity_check();
    for (int i = 0; ok && i < 10; ++i) ok = offline_cycle();
    if (ok) ok = peer_check() && login_check() && tls_check();
    puts(ok ? "SINOPIA ROUTE PASS" : "SINOPIA ROUTE FAIL");
}
