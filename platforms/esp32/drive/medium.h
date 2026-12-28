#pragma once
#include <stdbool.h>
#include <stdint.h>

enum { SECTOR = 512 };

// One card for the lifetime of this boot. All calls run on the reader task.
void drive_claim(uint32_t sectors);
bool drive_waiting(void);
bool drive_ejected(void);
bool drive_transfer(bool write, uint32_t lba, void *buffer, uint32_t blocks);
