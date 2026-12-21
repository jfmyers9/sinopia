#!/bin/sh
set -eu
# Existing Node tests look for the site under $CARGO_TARGET_DIR/web.
export CARGO_TARGET_DIR="${2%/web}"
exec "$1" --preserve-symlinks --preserve-symlinks-main --test platforms/web/*.test.mjs tests/conformance/dictionaries.test.mjs
