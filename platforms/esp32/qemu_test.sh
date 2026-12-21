#!/bin/sh
set -eu
# QEMU opens the flash image for writes. Never mutate the declared output.
firmware=platforms/esp32/firmware
cp "$firmware/dump-frame/qemu.bin" "$TEST_TMPDIR/qemu.bin"
chmod u+w "$TEST_TMPDIR/qemu.bin"
status=0
python3 "$firmware/qemu.py" --boot-dir "$TEST_TMPDIR" || status=$?
cp "$TEST_TMPDIR/qemu-uart.log" "$TEST_UNDECLARED_OUTPUTS_DIR/"
[ "$status" = 0 ] || exit "$status"
exec python3 platforms/esp32/verify.py --log "$TEST_TMPDIR/qemu-uart.log"
