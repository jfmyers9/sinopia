#!/bin/sh
set -eu
if [ "${SINOPIA_TEST_WINDOW:-}" = 1 ]; then
    xvfb-run -a -s '-screen 0 1024x1000x24' python3 -B tests/conformance/simulator.py -v Simulator.test_window
    exec xvfb-run -a -s '-screen 0 1024x1000x24' python3 -B platforms/desktop/tests/native_simulator.py \
        "$PWD/$SINOPIA_TEST_SIMULATOR" "$TEST_UNDECLARED_OUTPUTS_DIR/simulator"
fi
exec python3 -B tests/conformance/simulator.py -v
