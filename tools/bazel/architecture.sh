#!/bin/sh
set -eu
cd "$BUILD_WORKSPACE_DIRECTORY"
# Check Cargo's view too, including inactive optional dependencies.
python3 -B tools/test_architecture.py
python3 tools/check_architecture.py
python3 tools/bazel/check_pins.py
