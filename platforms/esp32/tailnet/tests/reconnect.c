// Exercise the native link state without sockets, IDF or a provider.
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#include <strings.h>

struct netif { unsigned index; };
struct ifreq { char ifr_name[16]; };
typedef struct { int id; } microlink_t;
typedef struct { bool active, fail; } esp_tls_t;

static unsigned destroys;
static int esp_tls_conn_destroy(esp_tls_t *tls) {
    assert(tls->active); // Includes failed closes. Never destroy twice.
    tls->active = false;
    ++destroys;
    return tls->fail ? -1 : 0;
}

#include "../native/connection.h"

#define NAME "reader.fixture.ts.net"
#define PEER 0x64400002u
#define LOCAL 0x64400001u

int main(void) {
    microlink_t ml = {1};
    struct netif vpn = {2}, replacement = {2};
    struct ifreq iface = {"wg2"}, renumbered = {"wg3"};
    session_t s = {.ml = &ml, .peer = PEER, .requested = true};
    esp_tls_t tls = {0};
    assert(release_tls(NULL) == -1);
    assert(release_tls(&s) == 0 && !destroys);
    // One reusable slot represents a heap with room for only one client.
    for (unsigned i = 0; i < 100; ++i) {
        assert(endpoint(&s, PEER, NAME, PEER, 8443, NAME));
        assert(bind_route(&s, &vpn, LOCAL, &iface));
        assert(s.ml == &ml && s.requested && s.port == 8443);
        assert(!s.tls && !s.verified && !s.bound && !tls.active);
        tls.active = true;
        s.tls = &tls;
        s.bound = true;
        s.verified = i % 3 != 0; // cancellation mid-handshake
        assert(release_tls(&s) == 0 && release_tls(&s) == 0);
        assert(destroys == i + 1 && !tls.active);
        assert(s.vpn == &vpn && s.local == LOCAL && s.peer == PEER);
    }
    assert(!bind_route(&s, &replacement, LOCAL, &iface));
    assert(!bind_route(&s, &vpn, LOCAL + 2, &iface));
    assert(!bind_route(&s, &vpn, LOCAL, &renumbered));

    session_t attempt = s;
    assert(!endpoint(&attempt, PEER, NAME, PEER, 443, NAME));
    assert(!endpoint(&attempt, PEER, NAME, PEER, 8443, NAME));
    attempt = s;
    assert(!endpoint(&attempt, PEER, NAME, PEER, 8443, "other.fixture.ts.net"));
    attempt = s;
    assert(!endpoint(&attempt, 0, NAME, PEER, 8443, NAME));
    attempt = s;
    assert(!endpoint(&attempt, PEER, NAME, PEER + 1, 8443, NAME));

    tls.active = tls.fail = true;
    s.tls = &tls;
    s.bound = s.verified = true;
    assert(release_tls(&s) == -1 && release_tls(&s) == -1);
    assert(!s.verified && !s.tls && !s.bound && destroys == 101);
    assert(!endpoint(&s, PEER, NAME, PEER, 8443, NAME));
}
