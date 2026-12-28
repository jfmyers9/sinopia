// Test the real MSC callbacks with a 16-sector memory card, no hardware.
#include <assert.h>
#include <string.h>
#include "medium.h"
#include "tusb.h"

static uint8_t card[16 * SECTOR];
static unsigned calls;
static bool fail;

bool drive_transfer(bool write, uint32_t lba, void *buffer, uint32_t blocks) {
    calls++;
    assert(lba < 16 && blocks <= 16 - lba);
    if (fail) return false;
    if (write) memcpy(card + lba * SECTOR, buffer, blocks * SECTOR);
    else memcpy(buffer, card + lba * SECTOR, blocks * SECTOR);
    return true;
}

bool tud_msc_set_sense(uint8_t lun, uint8_t key, uint8_t code, uint8_t qualifier) {
    (void)lun;
    (void)qualifier;
    assert(key && code);
    return true;
}

int main(void) {
    uint8_t data[4096] = {1};
    uint32_t sectors;
    uint16_t size;
    assert(!tud_msc_test_unit_ready_cb(0));
    drive_claim(0);
    assert(!drive_waiting());
    drive_claim(16);
    assert(drive_waiting());
    assert(tud_msc_write10_cb(0, 0, 0, data, 512) < 0);
    tud_mount_cb();
    assert(!drive_waiting() && !drive_ejected());
    tud_msc_capacity_cb(0, &sectors, &size);
    assert(sectors == 16 && size == SECTOR);
    assert(tud_msc_write10_cb(1, 0, 0, data, SECTOR) < 0);
    assert(tud_msc_read10_cb(0, 0, 1, data, SECTOR) < 0);
    assert(tud_msc_write10_cb(0, 0, 0, data, 511) < 0);
    assert(tud_msc_write10_cb(0, 0, 0, data, 4608) < 0);
    assert(tud_msc_write10_cb(0, 15, 0, data, 1024) < 0);
    assert(tud_msc_read10_cb(0, UINT32_MAX, 0, data, 1024) < 0);
    assert(calls == 0);
    data[4095] = 99;
    assert(tud_msc_write10_cb(0, 8, 0, data, 4096) == 4096);
    memset(data, 0, sizeof(data));
    assert(tud_msc_read10_cb(0, 8, 0, data, 4096) == 4096);
    assert(data[0] == 1 && data[4095] == 99);
    fail = true;
    assert(tud_msc_write10_cb(0, 0, 0, data, SECTOR) < 0);
    assert(calls == 3);
    uint8_t sync[16] = {0x35}, eject[16] = {SCSI_CMD_START_STOP_UNIT};
    assert(tud_msc_scsi_cb(0, sync, NULL, 0) == 0);
    assert(tud_msc_start_stop_cb(0, 0, false, false));
    assert(tud_msc_test_unit_ready_cb(0));
    assert(tud_msc_start_stop_cb(0, 0, false, true));
    assert(!drive_ejected());
    tud_mount_cb();
    assert(tud_msc_write10_cb(0, 0, 0, data, 512) < 0 && calls == 3);
    tud_msc_scsi_complete_cb(0, sync);
    assert(!drive_ejected());
    tud_msc_scsi_complete_cb(0, eject);
    assert(drive_ejected() && !tud_msc_test_unit_ready_cb(0));
}
