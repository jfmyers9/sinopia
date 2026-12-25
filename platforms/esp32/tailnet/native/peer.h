#pragma once
#include "cJSON.h"
#include <stdatomic.h>
#include <strings.h>

// Single writer on the coordination task. Capture the name before upstream
// truncates it. Once published, neither the name nor its binding can change
// in this session. A conflicting update revokes it until the next check.
typedef struct {
    char query[254], fqdn[254];
    double id;
    bool revoked;
    _Atomic uint32_t address;
} selection_t;

static const cJSON *field(const cJSON *object, const char *name) {
    return cJSON_GetObjectItemCaseSensitive(object, name);
}

static bool same_name(const char *name, const char *expected) {
    if (!name) return false;
    size_t n = strlen(expected);
    return !strncasecmp(name, expected, n)
        && (!name[n] || (name[n] == '.' && !name[n+1]));
}

static uint32_t peer_ip(const cJSON *peer) {
    const cJSON *addresses = field(peer, "Addresses");
    if (!cJSON_IsArray(addresses)) return 0;
    const char *cidr = cJSON_GetStringValue(cJSON_GetArrayItem(addresses, 0));
    if (!cidr) return 0;
    size_t n = strcspn(cidr, "/");
    char buf[16];
    if (!n || n >= sizeof(buf) || strcmp(cidr+n, "/32")) return 0;
    memcpy(buf, cidr, n);
    buf[n] = 0;
    struct in_addr ip;
    if (inet_pton(AF_INET, buf, &ip) != 1) return 0;
    uint32_t host = lwip_ntohl(ip.s_addr);
    return (host >> 22) == (0x64400000u >> 22) ? host : 0;
}

static bool expand_name(selection_t *s, const cJSON *root) {
    if (strchr(s->query, '.')) {
        if (!s->fqdn[0]) strcpy(s->fqdn, s->query);
        return true;
    }
    const char *name = cJSON_GetStringValue(field(field(root, "Node"), "Name"));
    if (!name) return s->fqdn[0] != 0;
    const char *suffix = strchr(name, '.');
    if (!suffix || suffix == name) return false;
    char expanded[254];
    int n = snprintf(expanded, sizeof(expanded), "%s%s", s->query, suffix);
    if (n < 0 || n >= sizeof(expanded)) return false;
    if (expanded[n-1] == '.') expanded[--n] = 0;
    const char *end = strchr(strchr(expanded, '.') + 1, '.');
    if (!end || strcasecmp(end, ".ts.net")) return false;
    if (!s->fqdn[0]) strcpy(s->fqdn, expanded);
    return !strcasecmp(expanded, s->fqdn);
}

// Constant extra storage, one pass over the already decoded map. Hand
// only the chosen peer to the bounded WireGuard queue, even on large maps.
static const cJSON *select_peer(selection_t *s, const cJSON *root) {
    if (!s->query[0] || s->revoked) return NULL;
    if (!expand_name(s, root)) goto revoke;
    const cJSON *full = field(root, "Peers");
    const cJSON *peers = full ? full : field(root, "PeersChanged");
    const cJSON *match = NULL, *item;
    uint32_t ip = s->address;
    cJSON_ArrayForEach(item, peers) {
        double id = cJSON_GetNumberValue(field(item, "ID"));
        const char *name = cJSON_GetStringValue(field(item, "Name"));
        if (!same_name(name, s->fqdn)) {
            if (s->id && s->id == id) goto revoke;
            continue;
        }
        uint32_t addr = peer_ip(item);
        if (match || !(id > 0 && id <= 9007199254740991.0) || id != (double)(uint64_t)id
            || !addr || (s->id && (s->id != id || addr != ip))
            || cJSON_IsTrue(field(item, "Expired"))) goto revoke;
        match = item;
        s->id = id;
        ip = addr;
    }
    if (full && !match) goto revoke;
    cJSON_ArrayForEach(item, field(root, "PeersRemoved")) {
        if (!cJSON_IsNumber(item) || item->valuedouble == s->id) goto revoke;
    }
    cJSON_ArrayForEach(item, field(root, "PeersChangedPatch")) {
        if (cJSON_GetNumberValue(field(item, "NodeID")) == s->id
            && (field(item, "KeyExpiry") || field(item, "Key")
                || cJSON_IsTrue(field(item, "Expired")))) goto revoke;
    }
    s->address = ip;
    return match;
revoke:
    s->revoked = true;
    s->address = 0;
    return NULL;
}
