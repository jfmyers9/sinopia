// QEMU only. verify.py supplies a disposable CA, leaf and server key.
#include "sinopia_fixture.h"
#include <strings.h>
#include "../native/connection.h"
#include "mbedtls/ssl.h"
#include <errno.h>
#include <fcntl.h>
#include <sys/time.h>

#define BOOK_HOST "reader.example.ts.net"
#define BOOK_ID "0123456789abcdef0123456789abcdef"

// A pair of in-memory lwIP interfaces, with no path to any other address.
// Add the server last so an unbound client would pick the wrong source.
static err_t forward(struct netif *src, struct pbuf *p, const ip4_addr_t *dest) {
    struct netif *peer = src->state;
    if (!ip4_addr_cmp(dest, netif_ip4_addr(peer))) return ERR_RTE;
    return netif_loop_output(peer, p);
}

static err_t pair_init(struct netif *n) {
    memcpy(n->name, "ts", 2);
    n->mtu = 1500;
    n->output = forward;
    return ERR_OK;
}

struct pair {
    struct fixture client;
    struct netif server;
    struct ifreq iface;
    bool ready;
};

static void pair_attach(void *arg) {
    struct pair *pair = arg;
    attach(&pair->client);
    if (!pair->client.valid) return;
    struct netif *vpn = &pair->client.vpn;
    struct netif *server = &pair->server;
    ip4_addr_t ip;
    IP4_ADDR(&ip, 100, 64, 0, 2);
    if (!netif_add(server, &ip, netif_ip4_netmask(vpn), NULL, vpn, pair_init, tcpip_input)) return;
    vpn->state = server;
    vpn->mtu = 1500;
    vpn->output = forward;
    netif_set_up(server);
    netif_set_link_up(server);
    snprintf(pair->iface.ifr_name, sizeof(pair->iface.ifr_name), "ts%u", (unsigned)server->num);
    pair->ready = true;
}

static void pair_detach(void *arg) {
    struct pair *pair = arg;
    if (pair->ready) netif_remove(&pair->server);
    if (pair->client.added) netif_remove(&pair->client.vpn);
}

// Both sessions are pumped serially on app_main. Always offer the same
// certificate, even on a wrong SNI, so only client verification rejects it.
static const char *expected_name;
static bool saw_name;

static int observe_name(mbedtls_ssl_context *ssl) {
    size_t size;
    const unsigned char *name = mbedtls_ssl_get_hs_sni(ssl, &size);
    saw_name = name && size == strlen(expected_name) && !memcmp(name, expected_name, size);
    return 0;
}

static bool retry(int rc) {
    return rc == ESP_TLS_ERR_SSL_WANT_READ || rc == ESP_TLS_ERR_SSL_WANT_WRITE;
}

static bool transfer(esp_tls_t *from, esp_tls_t *to, const char *msg) {
    char buf[384];
    size_t size = strlen(msg), sent = 0, received = 0;
    if (size > sizeof(buf)) return false;
    for (int i = 0; i < 200; ++i) {
        if (sent < size) {
            int n = esp_tls_conn_write(from, msg + sent, size - sent);
            if (n > 0) sent += n;
            else if (!retry(n)) return false;
        }
        int n = esp_tls_conn_read(to, buf + received, sizeof(buf) - received);
        if (n > 0) received += n;
        else if (!retry(n)) return false;
        if (received >= size) return sent == size && received == size && !memcmp(buf, msg, size);
        vTaskDelay(1);
    }
    return false;
}

static bool bookorbit(esp_tls_t *client, esp_tls_t *server) {
    static const char request[] =
        "GET /api/v1/koreader/syncs/progress/" BOOK_ID " HTTP/1.1\r\n"
        "Host: " BOOK_HOST "\r\nAccept: application/json\r\n"
        "X-Auth-User: synthetic\r\nX-Auth-Key: 00000000000000000000000000000000\r\n"
        "Connection: close\r\n\r\n";
    static const char body[] = "{\"document\":\"" BOOK_ID "\",\"percentage\":0.25,"
                               "\"progress\":\"/body/DocFragment[1]/body/p[1]/text().1\"}";
    char response[320];
    int size = snprintf(response, sizeof(response),
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n"
                        "Content-Length: %u\r\nConnection: close\r\n\r\n%s",
                        (unsigned)strlen(body), body);
    return size > 0 && size < sizeof(response) && transfer(client, server, request)
        && transfer(server, client, response);
}

static bool exchange(int listener, session_t *session, bool wrong_name) {
    expected_name = wrong_name ? "wrong.example.ts.net" : BOOK_HOST;
    saw_name = false;
    if (!endpoint(session, 0x64400002u, expected_name, 0x64400002u, 443, expected_name)
        || session->tls || session->bound) return false;
    esp_tls_cfg_t cfg = tls_config(&session->iface, expected_name);
    cfg.crt_bundle_attach = NULL;
    cfg.cacert_buf = test_ca;
    cfg.cacert_bytes = sizeof(test_ca);
    esp_tls_cfg_server_t srv = {
        .servercert_buf = test_cert, .servercert_bytes = sizeof(test_cert),
        .serverkey_buf = test_key, .serverkey_bytes = sizeof(test_key),
        .cert_select_cb = observe_name,
    };
    esp_tls_t *client = esp_tls_init(), *server = NULL;
    session->tls = client;
    session->bound = true;
    int fd = -1;
    bool connected = false, accepted = false, ok = false;
    for (int i = 0; client && i < 500; ++i) {
        if (!connected) {
            int rc = connect_step(session->peer, session->port, &cfg, client);
            if (rc < 0) {
                mbedtls_ssl_context *ssl = esp_tls_get_ssl_context(client);
                ok = wrong_name && saw_name && ssl
                    && mbedtls_ssl_get_verify_result(ssl) == MBEDTLS_X509_BADCERT_CN_MISMATCH;
                break;
            }
            connected = rc == 1;
            session->verified = connected;
        }
        if (fd < 0) {
            struct sockaddr_in src;
            socklen_t len = sizeof(src);
            fd = accept(listener, (struct sockaddr *)&src, &len);
            if (fd >= 0) {
                if (src.sin_addr.s_addr != lwip_htonl(0x64400001u)
                    || fcntl(fd, F_SETFL, O_NONBLOCK) < 0) break;
                server = esp_tls_init();
                if (!server || esp_tls_server_session_init(&srv, fd, server) != ESP_OK) break;
            } else if (errno != EAGAIN) break;
        }
        if (server && !accepted) {
            int rc = esp_tls_server_session_continue_async(server);
            if (rc && !retry(rc)) break;
            accepted = rc == 0;
        }
        if (connected && accepted) {
            ok = !wrong_name && saw_name
                && mbedtls_ssl_get_verify_result(esp_tls_get_ssl_context(client)) == 0
                && bookorbit(client, server);
            break;
        }
        vTaskDelay(1);
    }
    // Exercise the very same release as the firmware, including on a
    // rejected certificate. The listener and the lwIP pair stay up.
    int status = sinopia_ml_disconnect(session);
    if (server) esp_tls_server_session_delete(server);
    if (fd >= 0) close(fd);
    return ok && status == 0 && !session->tls && !session->verified && !session->bound
        && sinopia_ml_disconnect(session) == 0;
}

static bool tls_check(void) {
    static struct pair pair;
    // Fixed midpoint of the fixture's validity interval, no time service.
    struct timeval now = {.tv_sec = 1735776000};
    if (settimeofday(&now, NULL) || tcpip_callback_wait(pair_attach, &pair) != ERR_OK) return false;
    int fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    struct sockaddr_in addr = {.sin_family = AF_INET, .sin_port = lwip_htons(443),
                               .sin_addr.s_addr = lwip_htonl(0x64400002u)};
    bool ok = pair.ready && fd >= 0
        && !setsockopt(fd, SOL_SOCKET, SO_BINDTODEVICE, &pair.iface, sizeof(pair.iface))
        && !bind(fd, (struct sockaddr *)&addr, sizeof(addr)) && !listen(fd, 1)
        && !fcntl(fd, F_SETFL, O_NONBLOCK);
    session_t session = {.peer = 0x64400002u};
    for (int i = 1; ok && i <= 3; ++i) {
        ok = bind_route(&session, &pair.client.vpn, 0x64400001u, &pair.client.iface)
            && exchange(fd, &session, false);
        if (!ok) break;
        vTaskDelay(pdMS_TO_TICKS(100));
        const unsigned caps = MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT;
        printf("PROBE reconnect=%d internal=%u largest=%u psram=%u\n", i,
               (unsigned)heap_caps_get_free_size(caps),
               (unsigned)heap_caps_get_largest_free_block(caps),
               (unsigned)heap_caps_get_free_size(MALLOC_CAP_SPIRAM));
    }
    if (ok) {
        puts("PROBE TLS original SNI verified, BookOrbit GET 200");
        session_t mismatch = {.peer = 0x64400002u, .iface = pair.client.iface};
        ok = exchange(fd, &mismatch, true);
    }
    if (ok) puts("PROBE TLS wrong name rejected: CN mismatch");
    if (fd >= 0) close(fd);
    return tcpip_callback_wait(pair_detach, &pair) == ERR_OK && ok;
}
