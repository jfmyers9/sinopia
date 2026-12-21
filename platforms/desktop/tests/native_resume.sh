#!/bin/sh
set -eu
exec xvfb-run -a -s '-screen 0 1024x1000x24' \
    python3 "$1" "$2" "$TEST_UNDECLARED_OUTPUTS_DIR"
