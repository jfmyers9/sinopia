// Staged into the pinned MicroLink translation unit by build.py. One
// versioned NVS blob per reader. No peer cache, URL or service password.
#include "mbedtls/platform_util.h"

#define SINOPIA_NS "sinopia_ts"
#define IDENTITY "identity"
typedef struct {
    uint8_t version;
    uint8_t machine[32], node[32], disco[32];
} sinopia_identity_t;

static esp_err_t identity_open(nvs_handle_t *out, nvs_open_mode_t mode) {
    // Shared partition: never erase or reformat on initialization failure.
    esp_err_t err = nvs_flash_init();
    if (err != ESP_OK) return err;
    return nvs_open(SINOPIA_NS, mode, out);
}

static esp_err_t read_identity(nvs_handle_t h, sinopia_identity_t *id) {
    size_t size = sizeof(*id);
    esp_err_t err = nvs_get_blob(h, IDENTITY, id, &size);
    if (err != ESP_OK) return err;
    if (size != sizeof(*id) || id->version != 1) return ESP_ERR_INVALID_STATE;
    return ESP_OK;
}

// Called before any coordination traffic. If NVS fails, never enroll a
// replacement device silently. The coordinator still authorizes every run.
static bool storage_failed;
int sinopia_ml_storage_failed(void) { return storage_failed; }

static esp_err_t load_or_generate_keys(microlink_t *ml) {
    storage_failed = true;
    nvs_handle_t h;
    esp_err_t err = identity_open(&h, NVS_READWRITE);
    if (err != ESP_OK) return err;
    sinopia_identity_t id = {0};
    err = read_identity(h, &id);
    if (err == ESP_ERR_NVS_NOT_FOUND) {
        id.version = 1;
        generate_keypair(id.machine, ml->machine_public_key);
        generate_keypair(id.node, ml->wg_public_key);
        generate_keypair(id.disco, ml->disco_public_key);
        err = nvs_set_blob(h, IDENTITY, &id, sizeof(id));
        if (err == ESP_OK) err = nvs_commit(h);
        if (err == ESP_OK) {
            sinopia_identity_t check = {0};
            err = read_identity(h, &check);
            if (err == ESP_OK && memcmp(&id, &check, sizeof(id))) err = ESP_FAIL;
            mbedtls_platform_zeroize(&check, sizeof(check));
        }
    } else if (err == ESP_OK) {
        x25519_base(ml->machine_public_key, id.machine, 1);
        x25519_base(ml->wg_public_key, id.node, 1);
        x25519_base(ml->disco_public_key, id.disco, 1);
    }
    if (err == ESP_OK) {
        memcpy(ml->machine_private_key, id.machine, sizeof(id.machine));
        memcpy(ml->wg_private_key, id.node, sizeof(id.node));
        memcpy(ml->disco_private_key, id.disco, sizeof(id.disco));
    }
    storage_failed = err != ESP_OK;
    mbedtls_platform_zeroize(&id, sizeof(id));
    nvs_close(h);
    return err;
}

// Only called while the reader owns the idle station guard. Remove the
// identity before retiring its clock. Never erase the shared partition.
esp_err_t sinopia_identity_forget(void) {
    nvs_handle_t h;
    esp_err_t err = identity_open(&h, NVS_READONLY);
    if (err == ESP_ERR_NVS_NOT_FOUND) return ESP_OK;
    if (err != ESP_OK) return err;
    nvs_close(h);
    err = nvs_open(SINOPIA_NS, NVS_READWRITE, &h);
    if (err != ESP_OK) return err;
    err = nvs_erase_key(h, IDENTITY);
    if (err == ESP_ERR_NVS_NOT_FOUND) err = ESP_OK;
    if (err == ESP_OK) err = nvs_commit(h);
    if (err == ESP_OK) {
        err = nvs_erase_key(h, "ts_floor");
        if (err == ESP_ERR_NVS_NOT_FOUND) err = ESP_OK;
        if (err == ESP_OK) err = nvs_commit(h);
    }
    nvs_close(h);
    return err;
}
