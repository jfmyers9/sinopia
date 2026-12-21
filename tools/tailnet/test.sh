#!/bin/sh
set -eu
# The shelf deliberately refuses links in both its asset tree and its books.
# Stage regular files with the layout used by the existing Python checks.
root="$TEST_TMPDIR/shelf"
mkdir -p "$root/tools/tailnet" "$root/examples" "$root/target/web"
cp tools/tailnet/*.py "$root/tools/tailnet/"
cp examples/the-tide-clock.* "$root/examples/"
cp "$1"/* "$root/target/web/"
export CARGO_TARGET_DIR="$root/target"
if [ "$#" = 1 ]; then
    cd "$root"
    exec python3 -B -m unittest discover -s tools/tailnet -v
fi

export SINOPIA_TEST_DESKTOP="$PWD/$SINOPIA_TEST_DESKTOP"
export SINOPIA_TEST_KINDLE="$PWD/$SINOPIA_TEST_KINDLE"
export SINOPIA_TEST_WAVESHARE="$PWD/$SINOPIA_TEST_WAVESHARE"
mkdir -p "$root/target/debug" "$root/platforms/web/e2e" "$root/platforms/esp32" "$root/platforms/kindle"
ln -s "$SINOPIA_TEST_DESKTOP" "$root/target/debug/sinopia"
cp platforms/esp32/verify_tailnet.py "$root/platforms/esp32/"
cp platforms/kindle/verify*.py "$root/platforms/kindle/"
cp tools/tailnet/verify_web.mjs "$root/tools/tailnet/"
ln -s "$PWD/${3%/playwright/cli.js}" "$root/platforms/web/e2e/node_modules"
export PATH="$PWD/${2%/node}:$PATH"
cd "$root"
exec python3 -B tools/tailnet/verify.py --browser --devices
