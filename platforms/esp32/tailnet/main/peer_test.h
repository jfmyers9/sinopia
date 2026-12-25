#include "../native/peer.h"

static bool apply_map(selection_t *s, const char *json, uint32_t expected) {
    cJSON *root = cJSON_Parse(json);
    if (!root) return false;
    select_peer(s, root);
    cJSON_Delete(root);
    return s->address == expected;
}

#define PEER "{\"ID\":7,\"Name\":\"books.fixture.ts.net.\",\"Addresses\":[\"100.64.1.2/32\"]}"
#define FULL "{\"Node\":{\"Name\":\"reader.fixture.ts.net.\"},\"Peers\":[{},{},{},{}," PEER "]}"
static bool peer_check(void) {
    selection_t s = {.query = "Books"};
    if (!apply_map(&s, FULL, 0x64400102) || strcmp(s.fqdn, "Books.fixture.ts.net")
        || !apply_map(&s, "{\"PeersRemoved\":[7]}", 0)
        || !apply_map(&s, FULL, 0)) return false;
    selection_t full = {.query = "books.fixture.ts.net"};
    if (!apply_map(&full, FULL, 0x64400102)
        || !apply_map(&full, "{\"PeersChangedPatch\":[{\"NodeID\":7,\"Expired\":true}]}", 0)) return false;
    selection_t other = {.query = "books.other.ts.net"};
    selection_t duplicate = {.query = "books.fixture.ts.net"};
    selection_t lan = {.query = "books.fixture.ts.net"};
    return apply_map(&other, FULL, 0)
        && apply_map(&duplicate, "{\"Peers\":[" PEER "," PEER "]}", 0)
        && apply_map(&lan, "{\"Peers\":[{\"ID\":7,\"Name\":\"books.fixture.ts.net\",\"Addresses\":[\"192.168.1.1/32\"]}]}", 0);
}
#undef PEER
#undef FULL
