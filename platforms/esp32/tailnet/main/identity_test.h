// QEMU flash only. No service connection, radio or real credentials.
#include "nvs_flash.h"
#include "nvs.h"
#include "esp_system.h"
extern int sinopia_ml_forget(void);
extern int sinopia_ml_storage_failed(void);
extern void wireguard_tai64n_now(uint8_t *out);

// Exhaust only the emulator's disposable flash. A failed save must
// prevent even a temporary enrollment, without clearing other data.
static bool full_store_check(const microlink_config_t *config) {
    nvs_handle_t filler;
    if (nvs_open("fixture_fill", NVS_READWRITE, &filler) != ESP_OK) return false;
    esp_err_t status = ESP_OK;
    for (unsigned i = 0; i < 2048 && status == ESP_OK; i++) {
        char name[16];
        snprintf(name, sizeof(name), "k%u", i);
        status = nvs_set_u32(filler, name, i);
    }
    if (status != ESP_ERR_NVS_NOT_ENOUGH_SPACE || nvs_commit(filler) != ESP_OK ||
        microlink_init(config) || !sinopia_ml_storage_failed()) return false;
    if (nvs_erase_all(filler) != ESP_OK || nvs_commit(filler) != ESP_OK) return false;
    nvs_close(filler);
    puts("PROBE refused enrollment with full storage");
    return true;
}

static bool identity_check(void) {
    if (nvs_flash_init() != ESP_OK) return false;
    nvs_handle_t foreign, own;
    if (nvs_open("microlink", NVS_READWRITE, &foreign) != ESP_OK) return false;
    uint8_t previous[96], current[96], stamp[12], earlier[12];
    size_t len = sizeof(previous);
    esp_err_t status = nvs_get_blob(foreign, "fixture", previous, &len);
    bool boot = status == ESP_ERR_NVS_NOT_FOUND;
    if (!boot && (status != ESP_OK || len != sizeof(previous))) return false;
    microlink_config_t config = {.device_name = "sinopia-qemu", .max_peers = 4};
    microlink_t *client = microlink_init(&config);
    if (!client) return false;
    memcpy(current, client->machine_public_key, 32);
    memcpy(current + 32, client->wg_public_key, 32);
    memcpy(current + 64, client->disco_public_key, 32);
    microlink_destroy(client);
    wireguard_tai64n_now(stamp);
    if (boot) {
        // Use a sentinel in a foreign namespace to detect unexpected erasure.
        if (nvs_set_blob(foreign, "fixture", current, sizeof(current)) != ESP_OK ||
            nvs_set_blob(foreign, "first", stamp, sizeof(stamp)) != ESP_OK ||
            nvs_commit(foreign) != ESP_OK) return false;
        nvs_close(foreign);
        esp_restart();
    }
    len = sizeof(earlier);
    if (memcmp(previous, current, sizeof(current)) ||
        nvs_get_blob(foreign, "first", earlier, &len) != ESP_OK || len != sizeof(earlier)
        || memcmp(stamp, earlier, len) <= 0) return false;
    if (nvs_open("sinopia_ts", NVS_READWRITE, &own) != ESP_OK) return false;
    // Never replace a malformed record with a surprise new device.
    if (nvs_set_blob(own, "identity", stamp, 1) != ESP_OK ||
        nvs_commit(own) != ESP_OK || microlink_init(&config)) return false;
    len = 0;
    if (nvs_get_blob(own, "identity", NULL, &len) != ESP_OK || len != 1) return false;
    if (sinopia_ml_forget() || sinopia_ml_forget() ||
        nvs_get_blob(own, "identity", NULL, &len) != ESP_ERR_NVS_NOT_FOUND ||
        nvs_get_blob(own, "ts_floor", NULL, &len) != ESP_ERR_NVS_NOT_FOUND) return false;
    nvs_close(own);
    if (!full_store_check(&config)) return false;
    len = sizeof(previous);
    if (nvs_get_blob(foreign, "fixture", previous, &len) != ESP_OK ||
        memcmp(previous, current, sizeof(current))) return false;
    nvs_close(foreign);
    client = microlink_init(&config);
    if (!client) return false;
    bool fresh = memcmp(current, client->machine_public_key, 32) != 0;
    microlink_destroy(client);
    if (fresh) puts("PROBE identity reboot, isolation, corruption and forget passed");
    return fresh;
}
