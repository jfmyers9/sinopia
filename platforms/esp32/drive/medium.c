// Single-LUN, synchronous SD access. No filesystem or write-back cache.
#include "medium.h"
#include "tusb.h"

static uint32_t capacity;
static enum { CLOSED, WAITING, ONLINE, EJECTING, EJECTED } state;

void drive_claim(uint32_t sectors) {
    if (state == CLOSED && sectors) {
        capacity = sectors;
        state = WAITING;
    }
}

void tud_mount_cb(void) {
    if (state == WAITING) state = ONLINE;
}

// Bus resets, suspend and unplug are not evidence of a clean eject.
bool drive_waiting(void) { return state == WAITING; }
bool drive_ejected(void) { return state == EJECTED; }

void tud_msc_inquiry_cb(uint8_t lun, uint8_t vendor[8], uint8_t product[16], uint8_t rev[4]) {
    (void)lun;
    memcpy(vendor, "Sinopia ", 8);
    memcpy(product, "X4 Pro microSD  ", 16);
    memcpy(rev, "1.00", 4);
}

bool tud_msc_test_unit_ready_cb(uint8_t lun) {
    if (lun == 0 && state == ONLINE) return true;
    tud_msc_set_sense(lun, SCSI_SENSE_NOT_READY, 0x3a, 0);
    return false;
}

void tud_msc_capacity_cb(uint8_t lun, uint32_t *count, uint16_t *size) {
    *count = tud_msc_test_unit_ready_cb(lun) ? capacity : 0;
    *size = SECTOR;
}

static int32_t transfer(bool write, uint8_t lun, uint32_t lba, uint32_t offset,
                        void *buffer, uint32_t bytes) {
    if (!tud_msc_test_unit_ready_cb(lun)) return TUD_MSC_RET_ERROR;
    uint32_t blocks = bytes / SECTOR;
    if (!buffer || offset || !bytes || bytes % SECTOR || bytes > CFG_TUD_MSC_EP_BUFSIZE ||
        lba >= capacity || blocks > capacity - lba) {
        tud_msc_set_sense(lun, SCSI_SENSE_ILLEGAL_REQUEST, 0x21, 0);
        return TUD_MSC_RET_ERROR;
    }
    if (!drive_transfer(write, lba, buffer, blocks)) {
        tud_msc_set_sense(lun, SCSI_SENSE_MEDIUM_ERROR, write ? 0x0c : 0x11, 0);
        return TUD_MSC_RET_ERROR;
    }
    return (int32_t)bytes;
}

int32_t tud_msc_read10_cb(uint8_t lun, uint32_t lba, uint32_t offset, void *buf, uint32_t bytes) {
    return transfer(false, lun, lba, offset, buf, bytes);
}

int32_t tud_msc_write10_cb(uint8_t lun, uint32_t lba, uint32_t offset, uint8_t *buf, uint32_t bytes) {
    return transfer(true, lun, lba, offset, buf, bytes);
}

int32_t tud_msc_scsi_cb(uint8_t lun, const uint8_t cmd[16], void *buf, uint16_t size) {
    (void)buf;
    (void)size;
    // SYNCHRONIZE CACHE(10). Every write is already synchronous.
    if (cmd[0] == 0x35 && tud_msc_test_unit_ready_cb(lun)) return 0;
    tud_msc_set_sense(lun, SCSI_SENSE_ILLEGAL_REQUEST, 0x20, 0);
    return TUD_MSC_RET_ERROR;
}

bool tud_msc_start_stop_cb(uint8_t lun, uint8_t power, bool start, bool eject) {
    (void)power;
    if (!tud_msc_test_unit_ready_cb(lun)) return false;
    if (eject && !start) state = EJECTING;
    return true;
}

void tud_msc_scsi_complete_cb(uint8_t lun, const uint8_t cmd[16]) {
    // Wait for delivery of the command status wrapper before disconnecting.
    if (!lun && cmd[0] == SCSI_CMD_START_STOP_UNIT && state == EJECTING)
        state = EJECTED;
}
