// X4 Pro only. The Rust owner closes FAT, the reader and USB serial first.
#include "medium.h"
#include "driver/gpio.h"
#include "driver/sdmmc_host.h"
#include "esp_private/usb_phy.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "sdmmc_cmd.h"
#include "tusb.h"

static sdmmc_card_t card;

bool drive_transfer(bool write, uint32_t lba, void *buffer, uint32_t blocks) {
    // IDF handles DMA alignment. TinyUSB owns the buffer until we return.
    return (write ? sdmmc_write_sectors(&card, buffer, lba, blocks)
                  : sdmmc_read_sectors(&card, buffer, lba, blocks)) == ESP_OK;
}

static bool open_card(void) {
    // Same gate and one-bit slot as card/idf.rs. The FAT unmount deinitialized
    // the host and left GPIO5 high. Reopen as raw sectors at default speed.
    vTaskDelay(pdMS_TO_TICKS(80));
    if (gpio_set_level(GPIO_NUM_5, 0) != ESP_OK) return false;
    vTaskDelay(pdMS_TO_TICKS(120));
    sdmmc_host_t host = SDMMC_HOST_DEFAULT();
    sdmmc_slot_config_t slot = SDMMC_SLOT_CONFIG_DEFAULT();
    slot.width = 1;
    slot.clk = GPIO_NUM_41;
    slot.cmd = GPIO_NUM_42;
    slot.d0 = GPIO_NUM_40;
    slot.flags = SDMMC_SLOT_FLAG_INTERNAL_PULLUP;
    if (sdmmc_host_init() != ESP_OK ||
        sdmmc_host_init_slot(host.slot, &slot) != ESP_OK ||
        sdmmc_card_init(&host, &card) != ESP_OK ||
        card.csd.sector_size != SECTOR || card.csd.capacity <= 0)
        return false;
    uint8_t probe[SECTOR] __attribute__((aligned(4)));
    if (!drive_transfer(false, 0, probe, 1)) return false;
    drive_claim(card.csd.capacity);
    return true;
}

// TinyUSB's development VID and MSC-only PID for local builds.
uint8_t const *tud_descriptor_device_cb(void) {
    static const tusb_desc_device_t device = {
        .bLength = sizeof(tusb_desc_device_t), .bDescriptorType = TUSB_DESC_DEVICE,
        .bcdUSB = 0x0200, .bMaxPacketSize0 = CFG_TUD_ENDPOINT0_SIZE,
        .idVendor = 0xcafe, .idProduct = 0x4002, .bcdDevice = 0x0100,
        .iManufacturer = 1, .iProduct = 2, .bNumConfigurations = 1,
    };
    return (const uint8_t *)&device;
}

uint8_t const *tud_descriptor_configuration_cb(uint8_t index) {
    static const uint8_t config[] = {
        TUD_CONFIG_DESCRIPTOR(1, 1, 0, TUD_CONFIG_DESC_LEN + TUD_MSC_DESC_LEN, 0, 100),
        TUD_MSC_DESCRIPTOR(0, 0, 0x01, 0x81, 64),
    };
    return index ? NULL : config;
}

uint16_t const *tud_descriptor_string_cb(uint8_t index, uint16_t langid) {
    (void)langid;
    static const uint16_t language[] = {0x0304, 0x0409};
    static uint16_t string[24];
    if (!index) return language;
    if (index > 2) return NULL;
    const char *text = index == 1 ? "Sinopia" : "Sinopia X4 Pro";
    size_t length = strlen(text);
    string[0] = (TUSB_DESC_STRING << 8) | (2 * length + 2);
    for (size_t i = 0; i < length; i++) string[i + 1] = text[i];
    return string;
}

void sinopia_usb_drive(void) {
    usb_phy_handle_t phy;
    usb_phy_config_t config = {
        .controller = USB_PHY_CTRL_OTG, .target = USB_PHY_TARGET_INT,
        .otg_mode = USB_OTG_MODE_DEVICE, .otg_speed = USB_PHY_SPEED_FULL,
    };
    if (!open_card() || usb_new_phy(&config, &phy) != ESP_OK) esp_restart();
    // Leave a visible disconnect between Serial/JTAG and enumeration.
    vTaskDelay(pdMS_TO_TICKS(300));
    if (tusb_init()) {
        int64_t deadline = esp_timer_get_time() + 60000000;
        while (!drive_ejected()) {
            tud_task_ext(20, false);
            if (drive_waiting() && esp_timer_get_time() >= deadline) break;
        }
        tud_disconnect();
        vTaskDelay(pdMS_TO_TICKS(300));
        tusb_deinit(0);
    }
    usb_del_phy(phy);
    config.controller = USB_PHY_CTRL_SERIAL_JTAG;
    config.otg_mode = USB_PHY_MODE_DEFAULT;
    config.otg_speed = USB_PHY_SPEED_UNDEFINED;
    usb_new_phy(&config, &phy);
    // Rebuild every cache and file handle from the computer's final contents.
    esp_restart();
}
